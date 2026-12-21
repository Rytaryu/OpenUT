use openut_space::estimate::{
    EstimateOutput, Estimator, Gate, Method, Params, Phase, Reference, ReferenceId, TrackerSample,
};
use openut_space::{Quat, Vec3};

#[path = "common/loss_ridge_body.rs"]
mod leg;

const ORIGIN_US: u64 = 20_000_000;
const TRAIN_STEP_US: u64 = 100_000;
const LOSS_STEP_US: u64 = 10_000;
const STARTS_S: [u64; 6] = [120, 130, 140, 150, 160, 170];

fn configured(method: Method, guard: bool) -> Estimator {
    // Preserve the fixed LE-16 model while comparing only its learning guard.
    let mut params = Params {
        ridge_refs: 1.0,
        ridge_hip: 0.0,
        ridge_mu: 0.001,
        turn_ood: 0.0,
        ..Params::default()
    };
    params
        .set("learn_guard", if guard { "1" } else { "0" })
        .unwrap();
    let mut estimator = Estimator::new(params).unwrap();
    estimator.set_method(method);
    estimator.set_gate(Gate::Score);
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
    for (actual, expected) in [
        (actual.rotation.w, expected.rotation.w),
        (actual.rotation.x, expected.rotation.x),
        (actual.rotation.y, expected.rotation.y),
        (actual.rotation.z, expected.rotation.z),
    ] {
        assert_eq!(actual.to_bits(), expected.to_bits());
    }
    assert_eq!(actual.state, expected.state);
    assert_eq!(actual.phase, expected.phase);
    assert_eq!(actual.events, expected.events);
    assert_eq!(actual.clamped, expected.clamped);
}

// The body is unchanged. Its pelvis rotation is yaw * X-pitch, so rotating
// local X yields precisely the body's horizontal X direction despite sitting.
fn displaced_position(frame: &leg::Body, offset_m: f64) -> Vec3 {
    frame.samples[2].position
        + frame.samples[0]
            .rotation
            .rotate(Vec3::new(offset_m, 0.0, 0.0))
}

fn recorded_frame(tick: u64, runaway: bool) -> leg::Body {
    let at_us = ORIGIN_US + tick * TRAIN_STEP_US;
    let mut frame = leg::body(at_us);
    if runaway && (300..330).contains(&tick) {
        let elapsed_s = (tick - 300) as f64 / 10.0;
        frame.samples[2].position = displaced_position(&frame, 0.3 + elapsed_s);
    } else if runaway && (330..350).contains(&tick) {
        // Continuous drift ends at 33 s with offset 3.3 m. The sampled
        // tracked interval [30,33) has 30 rows; [33,35) has 20 lost rows.
        // The endpoint position is fixed, but each row keeps true rotation.
        let end = leg::body(ORIGIN_US + 33_000_000);
        frame.samples[2].position = displaced_position(&end, 3.3);
        frame.samples[2].status = 4;
        frame.samples[2].state = 1;
    }
    for reference in &mut frame.references {
        if reference.id == ReferenceId::Tracker(leg::RIGHT_ANKLE) {
            reference.position = frame.samples[2].position;
            reference.rotation = frame.samples[2].rotation;
            reference.valid = frame.samples[2].status == 2;
        }
    }
    frame
}

struct Replay {
    estimator: Estimator,
    repeated: Estimator,
    referenceable: [bool; 3],
    snapshots: Vec<Estimator>,
}

impl Replay {
    fn new(method: Method, guard: bool) -> Self {
        let estimator = configured(method, guard);
        Self {
            repeated: estimator.clone(),
            estimator,
            referenceable: [true; 3],
            snapshots: Vec::new(),
        }
    }

    fn train(&mut self, frame: &leg::Body) -> Vec<EstimateOutput> {
        let mut outputs = Vec::new();
        for (index, sample) in frame.samples.into_iter().enumerate() {
            let unavailable: Vec<_> = frame
                .samples
                .iter()
                .enumerate()
                .filter(|(i, value)| {
                    value.status != 2 || value.state != 0 || !self.referenceable[*i]
                })
                .map(|(_, value)| value.dev)
                .collect();
            let references = frame.references_for(sample.dev, &unavailable);
            let output = self.estimator.step(sample, &references);
            assert_output_bits(&output, &self.repeated.step(sample, &references));
            self.referenceable[index] = output.phase == Phase::Tracking && output.state == 0;
            outputs.push(output);
        }
        outputs
    }

    fn snapshot(&mut self) {
        self.snapshots.push(self.estimator.clone());
    }
}

fn assert_no_learning_guard(estimator: &Estimator) {
    assert_eq!(estimator.statistics().learning_guard, Default::default());
    for dev in [leg::WAIST, leg::LEFT_ANKLE, leg::RIGHT_ANKLE] {
        assert_eq!(estimator.learning_guard_statistics(dev), Default::default());
    }
}

#[derive(Clone, Copy, Default)]
struct SelectionCounts {
    ridge: u64,
    joint: u64,
    hold: u64,
    other: u64,
}

struct LossMetric {
    mean_m: f64,
    selection: SelectionCounts,
}

fn loss_mean(mut estimator: Estimator, start_s: u64) -> LossMetric {
    let mut repeated = estimator.clone();
    let mut total_error_m = 0.0;
    let mut selection = SelectionCounts::default();
    for tick in 0..3000 {
        let frame = leg::body(ORIGIN_US + start_s * 1_000_000 + tick * LOSS_STEP_US);
        let truth = frame.samples[2];
        let input = TrackerSample {
            status: 4,
            state: 1,
            ..truth
        };
        let references = frame.references_for(leg::RIGHT_ANKLE, &[leg::RIGHT_ANKLE]);
        let output = estimator.step(input, &references);
        assert_output_bits(&output, &repeated.step(input, &references));
        total_error_m += (output.position - truth.position).norm();
        match output.phase {
            Phase::Estimating => {
                if estimator
                    .diagnostics(leg::RIGHT_ANKLE)
                    .is_some_and(|state| state.ridge_active_mask.is_some())
                {
                    selection.ridge += 1;
                } else {
                    selection.joint += 1;
                }
            }
            Phase::Holding => selection.hold += 1,
            _ => selection.other += 1,
        }
    }
    LossMetric {
        mean_m: total_error_m / 3000.0,
        selection,
    }
}

#[test]
fn fixed_body_a_runaway_compares_guarded_unguarded_and_clean_six_start_losses() {
    let mut failures = Vec::new();
    for (method, name) in [(Method::Joint, "joint"), (Method::Ridge, "ridge")] {
        let mut baseline = Replay::new(method, true);
        let mut clean_unguarded = Replay::new(method, false);
        let mut guarded = Replay::new(method, true);
        let mut unguarded = Replay::new(method, false);
        for tick in 0..=1700 {
            if STARTS_S.contains(&(tick / 10)) && tick % 100 == 0 {
                baseline.snapshot();
                clean_unguarded.snapshot();
                guarded.snapshot();
                unguarded.snapshot();
            }
            if tick == 1700 {
                break;
            }
            let clean = recorded_frame(tick, false);
            let contaminated = recorded_frame(tick, true);
            let clean_on = baseline.train(&clean);
            let clean_off = clean_unguarded.train(&clean);
            for (on, off) in clean_on.iter().zip(&clean_off) {
                assert_output_bits(on, off);
            }
            assert_no_learning_guard(&baseline.estimator);
            assert_no_learning_guard(&clean_unguarded.estimator);
            let guarded_out = guarded.train(&contaminated);
            let unguarded_out = unguarded.train(&contaminated);
            for ((on, off), input) in guarded_out
                .iter()
                .zip(&unguarded_out)
                .zip(contaminated.samples)
            {
                if input.status == 2 {
                    assert_vector_bits(on.position, off.position);
                    assert_eq!(on.state, off.state);
                }
            }
        }
        for replay in [&baseline, &clean_unguarded, &guarded, &unguarded] {
            assert_eq!(replay.snapshots.len(), STARTS_S.len());
        }

        let mut totals_m = [0.0; 3];
        let mut selection_totals = [SelectionCounts::default(); 3];
        for (index, &start_s) in STARTS_S.iter().enumerate() {
            let metrics = [
                loss_mean(baseline.snapshots[index].clone(), start_s),
                loss_mean(guarded.snapshots[index].clone(), start_s),
                loss_mean(unguarded.snapshots[index].clone(), start_s),
            ];
            let means = metrics.each_ref().map(|metric| metric.mean_m);
            let clean_off = loss_mean(clean_unguarded.snapshots[index].clone(), start_s);
            assert_eq!(means[0].to_bits(), clean_off.mean_m.to_bits());
            for (total, mean) in totals_m.iter_mut().zip(means) {
                *total += mean / STARTS_S.len() as f64;
            }
            println!(
                "LE16 body=A method={name} start_s={start_s} baseline_cm={:.12} guarded_cm={:.12} unguarded_cm={:.12}",
                means[0] * 100.0,
                means[1] * 100.0,
                means[2] * 100.0,
            );
            for ((variant, metric), totals) in ["baseline", "guarded", "unguarded"]
                .into_iter()
                .zip(metrics)
                .zip(&mut selection_totals)
            {
                let selected = metric.selection;
                totals.ridge += selected.ridge;
                totals.joint += selected.joint;
                totals.hold += selected.hold;
                totals.other += selected.other;
                println!(
                    "LE16 selection body=A method={name} start_s={start_s} variant={variant} ridge_predictions={} joint_predictions={} hold_predictions={} other_predictions={}",
                    selected.ridge, selected.joint, selected.hold, selected.other,
                );
            }
        }
        let stats = guarded
            .estimator
            .learning_guard_statistics(leg::RIGHT_ANKLE);
        println!(
            "LE16 body=A method={name} start_s=mean6 baseline_cm={:.12} guarded_cm={:.12} unguarded_cm={:.12} detections_hmd={} detections_jump={} exclusion_starts={} excluded_samples={}",
            totals_m[0] * 100.0,
            totals_m[1] * 100.0,
            totals_m[2] * 100.0,
            stats.hmd,
            stats.jump,
            stats.starts,
            stats.samples,
        );
        for (variant, selected) in ["baseline", "guarded", "unguarded"]
            .into_iter()
            .zip(selection_totals)
        {
            println!(
                "LE16 selection body=A method={name} start_s=total6 variant={variant} ridge_predictions={} joint_predictions={} hold_predictions={} other_predictions={}",
                selected.ridge, selected.joint, selected.hold, selected.other,
            );
        }
        assert!(stats.hmd + stats.jump > 0);
        assert!(stats.starts > 0);
        assert!(stats.samples > 0);
        if totals_m[1] > totals_m[0] + 0.005 {
            failures.push(format!(
                "{name}: guarded={}cm > baseline+0.5cm={}cm",
                totals_m[1] * 100.0,
                (totals_m[0] + 0.005) * 100.0,
            ));
        }
        if totals_m[2] < totals_m[0] + 0.01 {
            failures.push(format!(
                "{name}: unguarded={}cm < baseline+1.0cm={}cm",
                totals_m[2] * 100.0,
                (totals_m[0] + 0.01) * 100.0,
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "fixed LE-16(6) quality acceptance failed; do not tune the fixture: {}",
        failures.join("; "),
    );
}
