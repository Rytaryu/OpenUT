use super::*;
use crate::estimate::ridge::leg_body::{body, rx};

const HIP: Vec3 = Vec3::new(-0.11, -0.05, 0.04);
const SHIN: Vec3 = Vec3::new(0.00, -0.42, 0.02);
const THIGH: f64 = 0.46;
const FORWARD: Vec3 = Vec3::new(0.0, 0.0, -1.0);

fn fit_baselines() -> Baselines {
    let baseline = FitBaseline {
        height_m: 0.0,
        hmd_height_m: 1.65,
        up: AXES[1],
        forward: FORWARD,
        scatter: [0.0; 4],
        samples: 5,
    };
    Baselines::new(
        Part::Left,
        &baseline,
        &FitBaseline {
            height_m: 0.94,
            ..baseline.clone()
        },
    )
    .unwrap()
}

fn real_model() -> Model {
    Model {
        hip: HIP,
        shin: SHIN,
        hinge: AXES[0],
        thigh: THIGH,
    }
}

/// Extend the common body with standing and seated motions that excite both
/// trackers' axes, plus a held-out horizontal posture using the same dimensions.
fn pose(tick: u64, on_foot: bool, horizontal: bool) -> (TrackerSample, Reference, f64, f64) {
    let at_us = tick * 100_000;
    let scene = body(at_us);
    let mut torso = scene.references[3];
    let mut foot = scene.samples[1];
    let standing = tick.is_multiple_of(2) || horizontal;
    let k = tick as f64;
    let lean = if standing {
        0.21 * (k * 0.13).sin()
    } else {
        0.4 * (k * 0.15).sin()
    };
    let whole_body = if horizontal { rx(1.4) } else { Quat::IDENTITY };
    torso.rotation = whole_body * Quat::yaw(0.21 * (k * 0.11).cos()) * rx(lean);
    let foot_rotation =
        whole_body * Quat::yaw(1.05 * (k * 0.175).sin()) * rx(1.35 * (k * 0.213).cos());
    let phi = if standing {
        -1.4 * (k * 0.213).cos() + 0.17 * (k * 0.07).cos()
    } else {
        1.30 - 1.4 * (k * 0.213).cos() + 0.16 * (k * 0.17).sin()
    };
    foot.rotation = foot_rotation;
    foot.position = Circle::new(
        real_model(),
        foot_rotation,
        (&torso).into(),
        fit_baselines(),
    )
    .unwrap()
    .point(phi);
    if on_foot {
        // The foot tracker rotates about the ankle and is offset over the top
        // of the foot. No single tracker-local vector leads back to the knee.
        foot.rotation = foot_rotation * rx(0.53 * (k * 0.423).sin());
        foot.position = foot.position + foot.rotation.rotate(FORWARD * 0.07);
    }
    let hmd_y = if standing { 1.65 } else { 1.08 };
    (foot, torso, hmd_y, phi)
}

fn trained(on_foot: bool) -> State {
    let mut state = State::default();
    let base = fit_baselines();
    for tick in 0..1800 {
        let (foot, torso, hmd_y, _) = pose(tick, on_foot, false);
        state.observe(&foot, &torso, hmd_y, base, true);
    }
    state
}

#[test]
fn standing_and_chair_fit_predicts_the_held_out_lying_ankle_with_a_known_knee_angle() {
    let state = trained(false);
    let fit = state.fitted.unwrap();
    assert!(fit.rms <= 0.001, "{fit:?}");
    assert!(state.samples.ready());
    for tick in 1800..1820 {
        let (foot, torso, _, phi) = pose(tick, false, true);
        let circle =
            Circle::new(fit.model, foot.rotation, (&torso).into(), fit_baselines()).unwrap();
        assert!(
            (circle.point(phi) - foot.position).norm() <= 0.01,
            "{fit:?}"
        );
    }
}

#[test]
fn the_foot_top_residual_reduces_weight_and_estimated_torso_adds_its_variance() {
    let mut ankle = trained(false);
    let mut top = trained(true);
    let mut estimated = ankle.clone();
    let (foot, raw, _, _) = pose(1800, false, true);
    let torso = Torso::from(&raw);
    let position = foot.position + Vec3::new(0.21, 0.11, -0.13);
    let baseline = fit_baselines();
    let variance = 0.04;
    let ankle = ankle
        .blend(&foot, torso, baseline, position, variance)
        .unwrap();
    let top = top
        .blend(&foot, torso, baseline, position, variance)
        .unwrap();
    let torso_variance = 0.025;
    let estimated = estimated
        .blend(
            &foot,
            Torso {
                variance: torso_variance,
                ..torso
            },
            baseline,
            position,
            variance,
        )
        .unwrap();
    assert!(top.sigma > ankle.sigma);
    assert!(top.weight < ankle.weight);
    let k_variance = ankle.sigma.powi(2) + torso_variance;
    assert!((estimated.weight - variance / (variance + k_variance)).abs() < 1e-12);
    assert!((estimated.variance - estimated.weight * k_variance).abs() < 1e-12);
}

#[test]
fn compares_circle_search_with_point_one_degree_exhaustive_search() {
    for i in 0..15 {
        let (foot, torso, _, _) = pose(1800 + i, false, i % 2 == 0);
        let circle = Circle::new(
            real_model(),
            foot.rotation,
            (&torso).into(),
            fit_baselines(),
        )
        .unwrap();
        let position = foot.position + Vec3::new(0.21, 0.11, -0.13);
        let cost = |phi| circle.cost(phi, position, 0.02);
        let exhaustive = (0..3600)
            .map(|i| (f64::from(i) * 0.1).to_radians())
            .min_by(|&a, &b| cost(a).total_cmp(&cost(b)))
            .unwrap();
        let (angle, _) = Branch::default().choose(0, cost).unwrap();
        assert!((circle.point(angle) - circle.point(exhaustive)).norm() <= 0.001);
    }
}

#[test]
fn resolves_the_minimum_on_both_sides_of_each_hip_limit() {
    // With this tracker pitch, the world hip bend is the circle angle minus 0.7 rad.
    let circle = Circle::new(
        real_model(),
        rx(-0.7),
        Torso {
            position: Vec3::new(0.0, 1.0, 0.0),
            rotation: Quat::IDENTITY,
            variance: 0.0,
        },
        fit_baselines(),
    )
    .unwrap();
    for hip_limit in [-30.0_f64, 135.0] {
        for offset in [0.0, -0.25, -0.05, 0.05, 0.25] {
            let target = circle.point((hip_limit + offset).to_radians() + 0.7);
            let cost = |angle| circle.cost(angle, target, 0.1);
            let (angle, _) = Branch::default().choose(0, cost).unwrap();
            let exhaustive = (0..3600)
                .map(|i| (f64::from(i) * 0.1).to_radians())
                .min_by(|&a, &b| cost(a).total_cmp(&cost(b)))
                .unwrap();
            let distance = (circle.point(angle) - circle.point(exhaustive)).norm();
            assert!(
                distance <= 0.001,
                "hip limit {hip_limit}°, offset {offset}°: {distance} m"
            );
        }
    }
}

#[test]
fn penalizes_the_bend_beyond_the_hips_range() {
    let circle = Circle {
        hip: Vec3::ZERO,
        shin: Vec3::ZERO,
        first: AXES[2] * 0.45,
        second: AXES[0] * 0.45,
        up: AXES[1],
        forward: FORWARD,
    };
    // The sideways tracker gives equally close forward and backward points.
    // A target behind the hip slightly favors the forbidden backward bend.
    let position = AXES[2] * 0.10;
    let (angle, _) = Branch::default()
        .choose(0, |angle| circle.cost(angle, position, 0.01))
        .unwrap();
    assert!(circle.thigh(angle).dot(FORWARD) >= 0.0);
    assert!(circle.cost(PI, position, 0.01) < circle.cost(0.0, position, 0.01));
}

#[test]
fn waits_half_a_second_for_a_consistently_better_branch() {
    let cost = |favor_other: bool| {
        move |phi: f64| {
            let preference = if favor_other { -2.0 } else { 2.0 };
            5.0 * phi.sin().powi(2) + preference * (1.0 - phi.cos()) * 0.5
        }
    };
    let mut branch = Branch::default();
    for tick in 0..20 {
        let (angle, switched) = branch.choose(tick * 100_000, cost(tick % 2 != 0)).unwrap();
        assert!(angle_distance(angle, 0.0) < STEP);
        assert!(!switched);
    }
    // The last alternating pose favored the other branch at 1.9 s.
    for at_us in [2_000_000, 2_100_000, 2_200_000, 2_300_000, 2_399_999] {
        let (angle, switched) = branch.choose(at_us, cost(true)).unwrap();
        assert!(angle_distance(angle, 0.0) < STEP);
        assert!(!switched);
    }
    let (angle, switched) = branch.choose(2_400_000, cost(true)).unwrap();
    assert!(angle_distance(angle, PI) < STEP);
    assert!(switched);
    assert!(!branch.choose(2_500_000, cost(true)).unwrap().1);

    let mut branch = Branch::default();
    branch.choose(0, cost(false)).unwrap();
    branch.choose(100_000, cost(true)).unwrap();
    let (angle, switched) = branch.choose(700_000, cost(true)).unwrap();
    assert!(angle_distance(angle, 0.0) < STEP);
    assert!(!switched, "A gap does not show a sustained advantage");
}

#[test]
fn bounds_bins_and_observes_only_one_fit_step_per_eligible_call() {
    let (foot, torso, _, _) = pose(0, false, false);
    let sample = Sample {
        at_us: 0,
        foot_rotation: foot.rotation,
        torso_rotation: torso.rotation,
        separation: foot.position - torso.position,
    };
    let mut samples = Samples::default();
    for bin in 0..100i8 {
        for item in 0..12 {
            samples.push(
                [0, bin, 0, 0],
                Sample {
                    at_us: bin as u64 * 12 + item,
                    ..sample
                },
            );
            assert!(samples.count <= SAMPLE_CAP);
        }
    }
    assert_eq!(samples.count, SAMPLE_CAP);
    assert_eq!(samples.bins[&[0, 99, 0, 0]].len(), PER_BIN);
    assert_eq!(samples.bins[&[0, 99, 0, 0]][0].at_us, 1192);
    assert!(!samples.bins.contains_key(&[0, 0, 0, 0]));

    let mut state = State::default();
    for tick in 0..600 {
        let (foot, torso, hmd_y, _) = pose(tick, false, false);
        state.observe(&foot, &torso, hmd_y, fit_baselines(), true);
    }
    assert!(state.samples.ready());
    assert!(state.iterating.is_none(), "Fit must wait for 60 s");
    for (tick, budget, remaining) in [
        (600, false, None),
        (601, true, Some(FIT_STEPS - 1)),
        (602, false, Some(FIT_STEPS - 1)),
        (603, true, Some(FIT_STEPS - 2)),
    ] {
        let (foot, torso, hmd_y, _) = pose(tick, false, false);
        state.observe(&foot, &torso, hmd_y, fit_baselines(), budget);
        assert_eq!(state.iterating.map(|(_, _, left)| left), remaining);
    }
}

#[test]
fn insufficient_samples_or_out_of_range_thigh_do_not_change_the_mix() {
    let (foot, torso, _, _) = pose(1800, false, false);
    let mut state = trained(false);
    let fitted = state.fitted.as_mut().unwrap();
    let length = fitted.model.thigh;
    fitted.model.thigh = 0.61;
    let blend =
        |s: &mut State| s.blend(&foot, (&torso).into(), fit_baselines(), foot.position, 0.04);
    assert!(blend(&mut state).is_none());
    state.fitted.as_mut().unwrap().model.thigh = length;
    assert!(blend(&mut state).is_some());
    state.samples = Samples::default();
    assert!(blend(&mut state).is_none());
}

#[test]
fn detecting_pose_does_not_refill_the_cleared_fit() {
    let mut state = trained(false);
    let (foot, torso, hmd_y, _) = pose(1800, false, false);
    state.refit(foot.at_us);
    assert!(state.fitted.is_none());
    assert_eq!(state.samples.count, 0);
    state.observe(&foot, &torso, hmd_y, fit_baselines(), true);
    assert_eq!(state.samples.count, 0);

    let (foot, torso, hmd_y, _) = pose(1801, false, false);
    state.observe(&foot, &torso, hmd_y, fit_baselines(), true);
    assert_eq!(state.samples.count, 1);
}
