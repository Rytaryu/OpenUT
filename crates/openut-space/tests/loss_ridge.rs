use std::sync::OnceLock;

use openut_space::estimate::{
    EstimateOutput, Estimator, EventKind, Gate, Method, Params, Phase, Reason, Reference,
    ReferenceId, TrackerSample,
};
use openut_space::{Quat, Vec3};

#[path = "common/loss_ridge_body.rs"]
mod leg;

fn configured(method: Method, gate: Gate) -> Estimator {
    let mut estimator = Estimator::default();
    estimator.set_method(method);
    estimator.set_gate(gate);
    estimator.set_calibrated(true, 0);
    estimator.observe_floor(0.0);
    estimator
}

fn assert_vector_bits(actual: Vec3, expected: Vec3) {
    assert_eq!(actual.x.to_bits(), expected.x.to_bits());
    assert_eq!(actual.y.to_bits(), expected.y.to_bits());
    assert_eq!(actual.z.to_bits(), expected.z.to_bits());
}

fn assert_output_bits(actual: &EstimateOutput, expected: &EstimateOutput) {
    assert_vector_bits(actual.position, expected.position);
    assert_vector_bits(actual.velocity, expected.velocity);
    assert_eq!(actual.state, expected.state);
    assert_eq!(actual.phase, expected.phase);
    assert_eq!(actual.events, expected.events);
    assert_eq!(actual.clamped, expected.clamped);
}

// Train exactly ten minutes, beginning twenty seconds into the analytic
// cycle, so the immediately following 30-second loss contains sitting AND
// standing up. These defaults and the fixture are never tuned to the metric.
fn trained_ridge() -> Estimator {
    static TRAINED: OnceLock<Estimator> = OnceLock::new();
    TRAINED
        .get_or_init(|| {
            let mut estimator = configured(Method::Ridge, Gate::Turn);
            for tick in 0..6000 {
                let frame = leg::body(20_000_000 + tick * 100_000);
                for sample in frame.samples {
                    let refs = frame.references_for(sample.dev, &[]);
                    let before = estimator.ridge_status(sample.dev).map_or(0, |s| s.solves);
                    let output = estimator.prepare(sample, &refs);
                    assert_vector_bits(output.position, sample.position);
                    assert_eq!(output.state, sample.state);
                    let prepared = estimator.ridge_status(sample.dev).map_or(0, |s| s.solves);
                    assert_eq!(prepared, before, "prepare must not solve");
                    estimator.learn(sample, &refs);
                    let learned = estimator.ridge_status(sample.dev).unwrap();
                    assert!(learned.solves - prepared <= 2);
                    assert!(learned.last_solves <= 2);
                }
            }
            estimator
        })
        .clone()
}

fn constant_sample(at_us: u64, status: i8, rotation: Quat) -> TrackerSample {
    TrackerSample {
        dev: leg::RIGHT_ANKLE,
        at_us,
        status,
        position: Vec3::new(0.25, 0.8, -0.125),
        rotation,
        velocity: Vec3::new(-0.0, 0.0, -0.0),
        state: if status == 2 { 0 } else { 1 },
    }
}

fn constant_hmd(at_us: u64) -> Reference {
    Reference {
        id: ReferenceId::Hmd,
        at_us,
        position: Vec3::new(0.0, 1.6, 0.0),
        rotation: Quat::IDENTITY,
        valid: true,
        worn: Some(true),
    }
}

#[test]
fn turn_gate_holds_at_9_9_resumes_at_10_and_latches_despite_better_hold_score() {
    let mut estimator = configured(Method::Joint, Gate::Turn);
    for tick in 0..1000 {
        let at_us = tick * 100_000;
        estimator.step(
            constant_sample(at_us, 2, Quat::yaw((tick as f64 * 0.01).sin())),
            &[constant_hmd(at_us)],
        );
    }
    let pair = estimator
        .pair_status(leg::RIGHT_ANKLE, ReferenceId::Hmd)
        .unwrap();
    assert!(pair.ready, "{pair:?}");
    assert!(pair.score_m.unwrap() >= pair.hold_score_m.unwrap());
    let initial = constant_sample(100_000_000, 4, Quat::IDENTITY);
    let hold = estimator.step(initial, &[constant_hmd(initial.at_us)]);
    assert_eq!(hold.phase, Phase::Holding);
    assert!(
        hold.events
            .iter()
            .any(|e| e.kind == EventKind::Hold && e.reason == Some(Reason::Still))
    );
    let below = TrackerSample {
        at_us: 100_100_000,
        rotation: leg::rx(9.9_f64.to_radians()),
        ..initial
    };
    let below_out = estimator.step(below, &[constant_hmd(below.at_us)]);
    assert_eq!(below_out.phase, Phase::Holding);
    assert_vector_bits(below_out.position, hold.position);
    let threshold = TrackerSample {
        at_us: 100_200_000,
        rotation: leg::rx(10.0_f64.to_radians()),
        ..initial
    };
    let resumed = estimator.step(threshold, &[constant_hmd(threshold.at_us)]);
    assert_eq!(resumed.phase, Phase::Estimating);
    assert!(resumed.events.iter().any(|e| e.kind == EventKind::Resume));
    assert_vector_bits(resumed.position, hold.position);
    let returned = TrackerSample {
        at_us: 100_300_000,
        ..initial
    };
    let latched = estimator.step(returned, &[constant_hmd(returned.at_us)]);
    assert_eq!(latched.phase, Phase::Estimating);
}

#[test]
fn ridge_fallback_is_bit_identical_before_ready_and_without_hmd() {
    for gate in [Gate::Score, Gate::Turn] {
        let mut joint = configured(Method::Joint, gate);
        let mut ridge = configured(Method::Ridge, gate);
        for tick in 0..500 {
            let frame = leg::body(tick * 100_000);
            for mut sample in frame.samples {
                if (220..240).contains(&tick) {
                    sample.status = 4;
                    sample.state = 1;
                }
                let refs = frame.references_for(sample.dev, &[]);
                assert_output_bits(&ridge.step(sample, &refs), &joint.step(sample, &refs));
            }
        }
        // The longer replay with no HMD must remain exactly the joint path,
        // regardless of how many other references or tracked samples exist.
        for tick in 500..1500 {
            let frame = leg::body(tick * 100_000);
            for mut sample in frame.samples {
                if (1300..1350).contains(&tick) {
                    sample.status = 4;
                    sample.state = 1;
                }
                let refs: Vec<_> = frame
                    .references_for(sample.dev, &[])
                    .into_iter()
                    .filter(|r| r.id != ReferenceId::Hmd)
                    .collect();
                assert_output_bits(&ridge.step(sample, &refs), &joint.step(sample, &refs));
            }
        }
    }
}

#[test]
fn every_method_and_gate_preserves_tracked_position_and_state_bits() {
    for method in [Method::Joint, Method::Ridge] {
        for gate in [Gate::Score, Gate::Turn] {
            let mut estimator = configured(method, gate);
            for tick in 0..800 {
                let frame = leg::body(tick * 100_000);
                for sample in frame.samples {
                    let out = estimator.step(sample, &frame.references_for(sample.dev, &[]));
                    assert_vector_bits(out.position, sample.position);
                    assert_vector_bits(out.velocity, sample.velocity);
                    assert_eq!(out.state, sample.state);
                    assert_eq!(out.phase, Phase::Tracking);
                }
            }
        }
    }
}

#[test]
fn simultaneous_ankle_loss_replay_is_deterministic_and_reports_fixed_fixture_metric() {
    for both in [false, true] {
        let mut ridge = trained_ridge();
        let mut repeated = ridge.clone();
        let mut joint = ridge.clone();
        joint.set_method(Method::Joint);
        joint.set_gate(Gate::Score);
        let lost: &[u32] = if both {
            &[leg::LEFT_ANKLE, leg::RIGHT_ANKLE]
        } else {
            &[leg::RIGHT_ANKLE]
        };
        let mut ridge_error = [0.0; 2];
        let mut joint_error = [0.0; 2];
        let mut count = [0_u64; 2];
        let mut selected = [false; 2];
        for tick in 0..3000 {
            let frame = leg::body(620_000_000 + tick * 10_000);
            for (index, &dev) in [leg::LEFT_ANKLE, leg::RIGHT_ANKLE].iter().enumerate() {
                if !lost.contains(&dev) {
                    continue;
                }
                let truth = frame.samples[(dev - 1) as usize];
                let input = TrackerSample {
                    status: 4,
                    state: 1,
                    ..truth
                };
                let refs = frame.references_for(dev, lost);
                let out = ridge.step(input, &refs);
                assert_output_bits(&out, &repeated.step(input, &refs));
                let baseline = joint.step(input, &refs);
                selected[index] |= out
                    .events
                    .iter()
                    .any(|e| e.reference == Some(ReferenceId::Ridge));
                ridge_error[index] += (out.position - truth.position).norm();
                joint_error[index] += (baseline.position - truth.position).norm();
                count[index] += 1;
            }
        }
        for (index, &dev) in [leg::LEFT_ANKLE, leg::RIGHT_ANKLE].iter().enumerate() {
            if count[index] == 0 {
                continue;
            }
            assert!(selected[index], "ridge was never selected for {dev}");
            let ridge_mean = ridge_error[index] / count[index] as f64;
            let joint_mean = joint_error[index] / count[index] as f64;
            // LE-10(13) explicitly allows a design follow-up if this provisional
            // goal fails. Keep the physical fixture and defaults unchanged and
            // report the actual result, rather than making that goal a fake pass.
            println!(
                "LE10(13) both={both} tracker={dev} ridge_mean_m={ridge_mean:.12} joint_mean_m={joint_mean:.12} half_goal={}",
                ridge_mean <= joint_mean * 0.5
            );
            assert!(ridge_mean.is_finite() && joint_mean.is_finite());
        }
    }
}

#[test]
fn ridge_reference_switches_and_recovery_start_at_the_previous_output() {
    let mut estimator = trained_ridge();
    let mut last = leg::body(619_900_000).samples[2].position;
    let mut established = false;
    let mut at_us = 620_000_000;
    for tick in 0..500 {
        at_us = 620_000_000 + tick * 10_000;
        let frame = leg::body(at_us);
        let sample = TrackerSample {
            status: 4,
            state: 1,
            ..frame.samples[2]
        };
        let out = estimator.step(
            sample,
            &frame.references_for(leg::RIGHT_ANKLE, &[leg::RIGHT_ANKLE]),
        );
        established |= out
            .events
            .iter()
            .any(|e| e.reference == Some(ReferenceId::Ridge));
        last = out.position;
        if established && out.phase == Phase::Estimating {
            break;
        }
    }
    assert!(established);
    at_us += 10_000;
    let frame = leg::body(at_us);
    let left_lost = TrackerSample {
        status: 4,
        state: 1,
        ..frame.samples[1]
    };
    estimator.step(
        left_lost,
        &frame.references_for(leg::LEFT_ANKLE, &[leg::RIGHT_ANKLE]),
    );
    let right = TrackerSample {
        status: 4,
        state: 1,
        ..frame.samples[2]
    };
    let switched = estimator.step(
        right,
        &frame.references_for(leg::RIGHT_ANKLE, &[leg::LEFT_ANKLE, leg::RIGHT_ANKLE]),
    );
    assert_vector_bits(switched.position, last);
    assert!(
        switched
            .events
            .iter()
            .any(|e| e.kind == EventKind::Switch && e.reference == Some(ReferenceId::Ridge))
    );
    last = switched.position;
    let mut returned = false;
    for _ in 0..150 {
        at_us += 10_000;
        let frame = leg::body(at_us);
        let left = estimator.step(
            frame.samples[1],
            &frame.references_for(leg::LEFT_ANKLE, &[leg::RIGHT_ANKLE]),
        );
        let unavailable: &[u32] = if left.phase == Phase::Tracking {
            &[leg::RIGHT_ANKLE]
        } else {
            &[leg::LEFT_ANKLE, leg::RIGHT_ANKLE]
        };
        let right = TrackerSample {
            status: 4,
            state: 1,
            ..frame.samples[2]
        };
        let out = estimator.step(right, &frame.references_for(leg::RIGHT_ANKLE, unavailable));
        if left.phase == Phase::Tracking {
            assert_vector_bits(out.position, last);
            assert!(out.events.iter().any(|e| e.kind == EventKind::Switch));
            returned = true;
            last = out.position;
            break;
        }
        last = out.position;
    }
    assert!(returned);
    at_us += 10_000;
    let frame = leg::body(at_us);
    let refs: Vec<_> = frame
        .references_for(leg::RIGHT_ANKLE, &[leg::RIGHT_ANKLE])
        .into_iter()
        .filter(|r| r.id != ReferenceId::Hmd)
        .collect();
    let right = TrackerSample {
        status: 4,
        state: 1,
        ..frame.samples[2]
    };
    let without_hmd = estimator.step(right, &refs);
    assert_vector_bits(without_hmd.position, last);
    assert!(
        without_hmd
            .events
            .iter()
            .any(|e| matches!(e.kind, EventKind::Switch | EventKind::Hold))
    );
    let stopped = estimator.step(
        TrackerSample {
            at_us: at_us + 10_000,
            ..right
        },
        &[],
    );
    assert_vector_bits(stopped.position, without_hmd.position);
    let recovery_at = at_us + 20_000;
    let recovery = leg::body(recovery_at).samples[2];
    let blend = estimator.step(recovery, &[]);
    assert_vector_bits(blend.position, stopped.position);
    assert_eq!(blend.phase, Phase::Blending);
    let after = leg::body(recovery_at + 1_100_000).samples[2];
    let recovered = estimator.step(after, &[]);
    assert_vector_bits(recovered.position, after.position);
    assert_eq!(recovered.state, after.state);
}

#[test]
fn ridge_defaults_in_fixture_are_the_documented_values() {
    let params = Params::default();
    assert_eq!(params.ridge_mu, 0.001);
    assert_eq!(params.ridge_ready_samples, 600);
    assert_eq!(params.ridge_offset_tau_s, 3.0);
    assert_eq!(params.ridge_range_margin, 0.1);
    assert_eq!(params.turn_deg, 10.0);
}

fn established_ridge_loss() -> (Estimator, u64, EstimateOutput) {
    let mut estimator = trained_ridge();
    let mut selected = false;
    for tick in 0..600 {
        let at_us = 620_000_000 + tick * 10_000;
        let frame = leg::body(at_us);
        let sample = TrackerSample {
            status: 4,
            state: 1,
            ..frame.samples[2]
        };
        let output = estimator.step(
            sample,
            &frame.references_for(leg::RIGHT_ANKLE, &[leg::RIGHT_ANKLE]),
        );
        selected |= output
            .events
            .iter()
            .any(|e| e.reference == Some(ReferenceId::Ridge));
        if selected && output.phase == Phase::Estimating {
            return (estimator, at_us, output);
        }
    }
    panic!("the unchanged two-joint fixture never selected ridge");
}

#[test]
fn unseen_lying_orientation_holds_and_resumes_continuously_with_turn_gate() {
    let (mut estimator, at_us, previous) = established_ridge_loss();
    let frame = leg::body(at_us + 10_000);
    assert!(
        frame.references_for(leg::RIGHT_ANKLE, &[]).iter().any(|r| {
            estimator
                .pair_status(leg::RIGHT_ANKLE, r.id)
                .is_some_and(|p| p.ready)
        }),
        "OOD must hold even with a usable joint pair"
    );
    let lying = TrackerSample {
        status: 4,
        state: 1,
        rotation: frame.samples[2].rotation * leg::rx(std::f64::consts::FRAC_PI_2),
        ..frame.samples[2]
    };
    let stopped = estimator.step(
        lying,
        &frame.references_for(leg::RIGHT_ANKLE, &[leg::RIGHT_ANKLE]),
    );
    assert_eq!(stopped.phase, Phase::Holding);
    assert_vector_bits(stopped.position, previous.position);
    assert!(
        stopped
            .events
            .iter()
            .any(|e| e.kind == EventKind::Hold && e.reason == Some(Reason::Ood))
    );
    let frame = leg::body(at_us + 20_000);
    let recovered = TrackerSample {
        status: 4,
        state: 1,
        ..frame.samples[2]
    };
    let resumed = estimator.step(
        recovered,
        &frame.references_for(leg::RIGHT_ANKLE, &[leg::RIGHT_ANKLE]),
    );
    assert_eq!(resumed.phase, Phase::Estimating);
    assert_vector_bits(resumed.position, stopped.position);
    assert!(
        resumed
            .events
            .iter()
            .any(|e| e.kind == EventKind::Resume && e.reference == Some(ReferenceId::Ridge))
    );
}

#[test]
fn score_gate_falls_back_continuously_after_ridge_leaves_the_trained_range() {
    let (mut estimator, at_us, previous) = established_ridge_loss();
    estimator.set_gate(Gate::Score);
    let frame = leg::body(at_us + 10_000);
    let lying = TrackerSample {
        status: 4,
        state: 1,
        rotation: frame.samples[2].rotation * leg::rx(std::f64::consts::FRAC_PI_2),
        ..frame.samples[2]
    };
    let fallback = estimator.step(
        lying,
        &frame.references_for(leg::RIGHT_ANKLE, &[leg::RIGHT_ANKLE]),
    );
    assert_vector_bits(fallback.position, previous.position);
    assert!(matches!(fallback.phase, Phase::Estimating | Phase::Holding));
    assert!(
        fallback
            .events
            .iter()
            .any(|e| matches!(e.kind, EventKind::Switch | EventKind::Hold))
    );
    assert!(
        fallback
            .events
            .iter()
            .all(|e| e.reference != Some(ReferenceId::Ridge))
    );
}

fn linear_scene(at_us: u64) -> (TrackerSample, Vec<Reference>) {
    let t = at_us as f64 / 1e6;
    let a = 0.2 * (t * 0.3).sin();
    let b = 0.2 * (t * 0.2).cos();
    let sample = TrackerSample {
        position: Vec3::new(a + b, 0.8, 0.0),
        ..constant_sample(at_us, 2, Quat::IDENTITY)
    };
    let hmd = constant_hmd(at_us);
    let refs = vec![
        hmd,
        Reference {
            id: ReferenceId::Left,
            position: Vec3::new(a, 1.0, 0.0),
            ..hmd
        },
        Reference {
            id: ReferenceId::Right,
            position: Vec3::new(b, 1.0, 0.0),
            ..hmd
        },
    ];
    (sample, refs)
}

#[test]
fn recorded_ridge_score_equals_a_forked_real_loss_with_frozen_coefficients() {
    let mut tracking = configured(Method::Ridge, Gate::Score);
    for tick in 0..1200 {
        let (sample, refs) = linear_scene(tick * 100_000);
        tracking.step(sample, &refs);
    }
    let mut replay = tracking.clone();
    let mut comparisons = [false; 2];
    for tick in 0..=300 {
        let at_us = 120_000_000 + tick * 100_000;
        let (sample, refs) = linear_scene(at_us);
        let lost = TrackerSample {
            status: 4,
            state: 1,
            ..sample
        };
        let output = replay.step(lost, &refs);
        if tick == 0 {
            assert!(
                output
                    .events
                    .iter()
                    .any(|e| e.reference == Some(ReferenceId::Ridge)),
                "{output:?}"
            );
        }
        assert_eq!(output.phase, Phase::Estimating);
        assert!(!output.clamped);
        tracking.step(sample, &refs);
        let horizon = match tick {
            30 => Some(0),
            300 => Some(1),
            _ => None,
        };
        if let Some(horizon) = horizon {
            let status = tracking.ridge_status(sample.dev).unwrap();
            let subset = status.subsets.iter().find(|s| s.mask == 3).unwrap();
            let error = subset.errors[horizon].as_ref().unwrap();
            assert_eq!(error.start_us, 120_000_000);
            let actual = output.position - sample.position;
            assert!(
                (actual - error.model).norm() <= 1e-9,
                "horizon={horizon} error={}",
                (actual - error.model).norm()
            );
            comparisons[horizon] = true;
        }
    }
    assert_eq!(comparisons, [true, true]);
}

#[test]
fn ridge_available_but_more_erroneous_than_a_joint_pair_keeps_joint_output_bits() {
    let trained = trained_ridge();
    let mut checked = false;
    for dev in [leg::WAIST, leg::LEFT_ANKLE, leg::RIGHT_ANKLE] {
        let ridge = trained.ridge_status(dev).unwrap();
        let all = ridge.subsets.iter().find(|s| s.mask == 15).unwrap();
        let frame = leg::body(620_000_000);
        let references = frame.references_for(dev, &[]);
        let best = references
            .iter()
            .filter_map(|r| trained.pair_status(dev, r.id))
            .filter(|p| p.ready)
            .min_by(|a, b| a.score_m.unwrap().total_cmp(&b.score_m.unwrap()));
        println!(
            "comparison dev={dev} ridge_score={:?} ridge_hold={:?} best_joint={:?}",
            all.score_m,
            all.hold_score_m,
            best.as_ref().map(|p| (p.score_m, p.hold_score_m))
        );
        if let Some(best) = best
            && all.ready
            && all.pairs[1] >= trained.params().ready_pairs
            && all.score_m.is_some_and(|score| {
                score <= trained.params().use_max_m && score > best.score_m.unwrap()
            })
        {
            let mut experimental = trained.clone();
            experimental.set_gate(Gate::Score);
            let mut baseline = trained.clone();
            baseline.set_method(Method::Joint);
            baseline.set_gate(Gate::Score);
            let input = TrackerSample {
                status: 4,
                state: 1,
                ..frame.samples[(dev - 1) as usize]
            };
            assert_output_bits(
                &experimental.step(input, &references),
                &baseline.step(input, &references),
            );
            checked = true;
        }
    }
    assert!(
        checked,
        "the unchanged fixture must exercise a usable ridge candidate worse than a usable joint"
    );
}

#[test]
fn an_eligible_but_out_of_range_ridge_keeps_the_joint_output_bits() {
    let mut experimental = configured(Method::Ridge, Gate::Score);
    for tick in 0..1200 {
        let (sample, references) = linear_scene(tick * 100_000);
        experimental.step(sample, &references);
    }
    let mut baseline = experimental.clone();
    baseline.set_method(Method::Joint);
    let status = experimental.ridge_status(leg::RIGHT_ANKLE).unwrap();
    let full = status.subsets.iter().find(|s| s.mask == 3).unwrap();
    assert!(full.ready && full.pairs[1] >= experimental.params().ready_pairs);
    assert!(full.score_m.unwrap() <= experimental.params().use_max_m);
    let (mut sample, references) = linear_scene(120_000_000);
    sample.status = 4;
    sample.state = 1;
    sample.rotation = leg::rx(std::f64::consts::FRAC_PI_2);
    assert_output_bits(
        &experimental.step(sample, &references),
        &baseline.step(sample, &references),
    );
}

#[test]
fn physical_fixture_sits_with_vertical_shins_and_a_backward_tilted_pelvis() {
    let standing = leg::body(0);
    let seated = leg::body(35_000_000);
    assert_eq!(
        standing.samples[0].position.y - seated.samples[0].position.y,
        0.45
    );
    for ankle in [1, 2] {
        assert!((standing.samples[ankle].position.y - 0.05).abs() <= 1e-12);
        assert!((seated.samples[ankle].position.y - 0.05).abs() <= 1e-12);
        let yaw = seated.samples[ankle].rotation;
        let relative = yaw
            .conjugate()
            .rotate(seated.samples[ankle].position - seated.samples[0].position);
        assert!((relative.y + 0.45).abs() <= 1e-12);
        assert!((relative.z + 0.45).abs() <= 1e-12);
        let shin_up = yaw.rotate(Vec3::new(0.0, 1.0, 0.0));
        assert!((shin_up - Vec3::new(0.0, 1.0, 0.0)).norm() <= 1e-12);
        let pelvis_up = yaw
            .conjugate()
            .rotate(seated.samples[0].rotation.rotate(Vec3::new(0.0, 1.0, 0.0)));
        assert!((pelvis_up.z - 10.0_f64.to_radians().sin()).abs() <= 1e-12);
    }
}

#[test]
fn losing_ridge_after_a_twenty_centimeter_divergence_never_jumps_to_joint_history() {
    let mut estimator = configured(Method::Ridge, Gate::Score);
    for tick in 0..1200 {
        let (sample, references) = linear_scene(tick * 100_000);
        estimator.step(sample, &references);
    }
    let mut joint = estimator.clone();
    joint.set_method(Method::Joint);
    let (initial, start_references) = linear_scene(120_000_000);
    let start_a = start_references[1].position.x;
    let start_b = start_references[2].position.x;
    let mut previous = initial.position;
    let mut separated = None;
    for tick in 0..200 {
        let at_us = 120_000_000 + tick * 100_000;
        let u = (tick as f64 / 50.0).min(1.0);
        let a = start_a + (0.29 - start_a) * u;
        let b = start_b + (0.29 - start_b) * u;
        let sample = TrackerSample {
            at_us,
            status: 4,
            state: 1,
            position: Vec3::new(a + b, 0.8, 0.0),
            ..initial
        };
        let mut references = start_references.clone();
        for reference in &mut references {
            reference.at_us = at_us;
        }
        references[1].position.x = a;
        references[2].position.x = b;
        let actual = estimator.step(sample, &references);
        let baseline = joint.step(sample, &references);
        assert!(
            (actual.position - previous).norm() <= Params::default().max_speed_m_s * 0.1 + 1e-12
        );
        previous = actual.position;
        if (actual.position - baseline.position).norm() >= 0.20 {
            assert_eq!(actual.phase, Phase::Estimating);
            separated = Some((sample, references, actual.position, baseline.position));
            break;
        }
    }
    let (sample, mut references, previous, joint_position) =
        separated.expect("ridge must actually diverge by 0.20 m before losing HMD");
    references.retain(|r| r.id != ReferenceId::Hmd);
    for reference in &mut references {
        reference.at_us += 100_000;
    }
    let sample = TrackerSample {
        at_us: sample.at_us + 100_000,
        ..sample
    };
    let switched = estimator.step(sample, &references);
    assert_eq!(
        switched.phase,
        Phase::Estimating,
        "a usable joint pair must remain"
    );
    assert_vector_bits(switched.position, previous);
    assert!((switched.position - joint_position).norm() >= 0.20);
    assert!(
        switched
            .events
            .iter()
            .any(|e| e.kind == EventKind::Switch && e.reference != Some(ReferenceId::Ridge))
    );
    let stopped = estimator.step(
        TrackerSample {
            at_us: sample.at_us + 100_000,
            ..sample
        },
        &[],
    );
    assert_eq!(stopped.phase, Phase::Holding);
    assert_vector_bits(stopped.position, switched.position);
    let recovery = TrackerSample {
        at_us: sample.at_us + 200_000,
        status: 2,
        state: 0,
        position: sample.position + Vec3::new(0.3, 0.0, 0.0),
        ..sample
    };
    let blending = estimator.step(recovery, &[]);
    assert_eq!(blending.phase, Phase::Blending);
    assert_vector_bits(blending.position, stopped.position);
    let mut previous = blending.position;
    for tick in 1..=120 {
        let sample = TrackerSample {
            at_us: recovery.at_us + tick * 10_000,
            ..recovery
        };
        let output = estimator.step(sample, &[]);
        assert!(
            (output.position - previous).norm() <= Params::default().max_speed_m_s * 0.01 + 1e-12
        );
        previous = output.position;
        if tick == 120 {
            assert_eq!(output.phase, Phase::Tracking);
            assert_vector_bits(output.position, recovery.position);
            assert_eq!(output.state, recovery.state);
        }
    }
}
