//! Poses after standby: SB-4 (3) to (5).

use super::super::super::{EstimateOutput, Method, Phase};
use super::*;

const TORSO: u32 = 1;
const FOOT: u32 = 2;
const OTHER: u32 = 3;
const STEP: u64 = 100_000;
/// The foot is lost here, after two minutes of learning.
const LOST: u64 = 120_000_000;
const ASLEEP: u64 = LOST + 5_000_000;

fn around_x(angle: f64) -> Quat {
    let (sin, cos) = (angle * 0.5).sin_cos();
    Quat::new(cos, sin, 0.0, 0.0)
}

/// The HMD and three trackers. Both feet are rigidly fixed to the torso, so
/// their poses are linear in the inputs that remain after standby.
fn poses(at_us: u64) -> [(Vec3, Quat); 4] {
    let t = at_us as f64 / 1e6;
    let hmd = (
        Vec3::new(
            0.3 * (0.5 * t).sin(),
            1.6 + 0.05 * (1.1 * t).sin(),
            0.2 * (0.33 * t).sin(),
        ),
        Quat::yaw(0.5 * (0.27 * t).sin()) * around_x(0.2 * (0.7 * t).sin()),
    );
    let turn = Quat::yaw(0.5 * (0.27 * t).sin() + 0.4 * (0.41 * t).sin())
        * around_x(0.2 * (0.63 * t).sin());
    let torso = hmd.0 + Vec3::new(0.05 * (0.9 * t).sin(), -0.6, 0.05 * (0.8 * t).cos());
    let foot = |x: f64| {
        (
            torso + turn.rotate(Vec3::new(x, -0.7, 0.05)),
            turn * Quat::yaw(2.0 * x) * around_x(0.3),
        )
    };
    [hmd, (torso, turn), foot(-0.1), foot(0.1)]
}

fn references(at_us: u64) -> Vec<Reference> {
    let ids = [
        ReferenceId::Hmd,
        ReferenceId::Tracker(TORSO),
        ReferenceId::Tracker(FOOT),
        ReferenceId::Tracker(OTHER),
    ];
    ids.into_iter()
        .zip(poses(at_us))
        .map(|(id, (position, rotation))| Reference {
            id,
            at_us,
            position,
            rotation,
            valid: id != ReferenceId::Tracker(FOOT) || at_us < LOST,
            worn: None,
        })
        .collect()
}

fn step(estimator: &mut Estimator, dev: u32, at_us: u64, status: i8) -> EstimateOutput {
    let (position, rotation) = poses(at_us)[dev as usize];
    let sample = TrackerSample {
        dev,
        at_us,
        status,
        position,
        rotation,
        velocity: Vec3::ZERO,
        state: u8::from(status != 2),
    };
    estimator.step(sample, &references(at_us))
}

fn learned(method: Method) -> (Estimator, EstimateOutput) {
    learned_with(method, Params::default())
}

fn learned_with(method: Method, params: Params) -> (Estimator, EstimateOutput) {
    let params = Params {
        ridge_ready_samples: 300,
        ..params
    };
    let mut estimator = Estimator::new(params).unwrap();
    estimator.set_method(method);
    estimator.set_gate(Gate::Turn);
    estimator.set_calibrated(true, 0);
    let mut last = None;
    for at_us in (0..=ASLEEP).step_by(STEP as usize) {
        for dev in [TORSO, FOOT, OTHER] {
            let status = if dev == FOOT && at_us >= LOST { 4 } else { 2 };
            let output = step(&mut estimator, dev, at_us, status);
            if dev == FOOT {
                last = Some(output);
            }
        }
    }
    (estimator, last.unwrap())
}

fn standby(method: StandbyMethod, last: &EstimateOutput) -> Standby {
    Standby::new(FOOT, method, false, ASLEEP, last.position, last.rotation)
}

fn degrees(a: Quat, b: Quat) -> f64 {
    to_vector(a * b.conjugate()).norm().to_degrees()
}

/// Steps the visible trackers and then the standby, `seconds` long.
fn run(
    standby: &mut Standby,
    estimator: &mut Estimator,
    from_us: u64,
    seconds: u64,
    edit: impl Fn(&mut Vec<Reference>),
) -> Vec<(u64, StandbyPose)> {
    (1..=seconds * 10)
        .map(|i| {
            let at_us = from_us + i * STEP;
            for dev in [TORSO, OTHER] {
                step(estimator, dev, at_us, 2);
            }
            let mut references = references(at_us);
            edit(&mut references);
            (at_us, standby.step(estimator, &references, at_us))
        })
        .collect()
}

#[test]
fn ridge_finds_a_pose_that_the_other_devices_determine() {
    let (mut estimator, last) = learned(Method::Ridge);
    assert_eq!(last.phase, Phase::Estimating);
    let mut standby = standby(StandbyMethod::Ridge, &last);
    let poses_seen = run(&mut standby, &mut estimator, ASLEEP, 60, |_| {});
    // It starts from the last pose, and never exceeds the speed limit.
    assert!((poses_seen[0].1.position - last.position).norm() < 1e-9);
    assert!(degrees(poses_seen[0].1.rotation, last.rotation) < 1e-6);
    for pair in poses_seen.windows(2) {
        assert!((pair[1].1.position - pair[0].1.position).norm() <= 0.4 + 1e-9);
    }
    let mut turned: f64 = 0.0;
    for (at_us, pose) in &poses_seen {
        assert!(!pose.held);
        let rows = pose.rotation.to_matrix();
        let product = rows * rows.transpose();
        for (i, row) in product.rows.iter().enumerate() {
            for (j, value) in row.iter().enumerate() {
                assert!((value - f64::from(u8::from(i == j))).abs() < 1e-12);
            }
        }
        assert!((rows.determinant() - 1.0).abs() < 1e-12);
        // The start's difference has a time constant of three seconds.
        if *at_us >= ASLEEP + 15_000_000 {
            let (position, rotation) = poses(*at_us)[FOOT as usize];
            assert!((pose.position - position).norm() < 0.01, "{at_us}");
            assert!(degrees(pose.rotation, rotation) < 2.0, "{at_us}");
        }
        turned = turned.max(degrees(pose.rotation, last.rotation));
    }
    assert!(turned > 20.0, "the body turns: {turned}");
}

#[test]
fn both_differences_at_the_start_shrink_with_the_ridge_time_constant() {
    let (estimator, _) = learned(Method::Ridge);
    let start = |shift: f64, angle: f64| {
        let mut estimator = estimator.clone();
        let (position, rotation) = poses(ASLEEP)[FOOT as usize];
        let mut standby = Standby::new(
            FOOT,
            StandbyMethod::Ridge,
            false,
            ASLEEP,
            position + Vec3::new(shift, 0.0, 0.0),
            Quat::yaw(angle) * rotation,
        );
        run(&mut standby, &mut estimator, ASLEEP, 7, |_| {})
    };
    let (plain, moved) = (start(0.0, 0.0), start(0.2, 0.7));
    // 0.2 m is under `start_m`, so both use the exponential branch. The first
    // pose is the connection; compare one and two time constants after it.
    for (seconds, share) in [(3.0, (-1.0_f64).exp()), (6.0, (-2.0_f64).exp())] {
        let i = (seconds * 10.0) as usize;
        let shift = (moved[i].1.position - plain[i].1.position).norm();
        let angle = degrees(moved[i].1.rotation, plain[i].1.rotation).to_radians();
        assert!((shift - 0.2 * share).abs() < 1e-3, "{seconds} {shift}");
        assert!((angle - 0.7 * share).abs() < 5e-3, "{seconds} {angle}");
    }
}

#[test]
fn nothing_usable_stays_at_the_last_pose() {
    let mut nothing = Vec::new();
    // No ridge regression at all.
    let (joint, last) = learned(Method::Joint);
    nothing.push((joint, last));
    // No subset has learned enough.
    let (mut estimator, last) = learned(Method::Ridge);
    estimator.params.ridge_ready_samples = 1_000_000;
    nothing.push((estimator, last));
    for (estimator, last) in nothing {
        let run = |method| {
            run(
                &mut standby(method, &last),
                &mut estimator.clone(),
                ASLEEP,
                5,
                |_| {},
            )
        };
        let ridge = run(StandbyMethod::Ridge);
        assert_eq!(ridge, run(StandbyMethod::Hold));
        for (_, pose) in ridge {
            assert!(pose.held);
            assert_eq!(pose.position, last.position);
            assert!(degrees(pose.rotation, last.rotation) < 1e-6);
        }
    }
}

#[test]
fn a_missing_hmd_or_an_unlearned_input_stops_and_continues_without_a_jump() {
    let (estimator, last) = learned(Method::Ridge);
    for hmd_missing in [true, false] {
        let stop = |references: &mut Vec<Reference>| {
            if hmd_missing {
                references.retain(|r| r.id != ReferenceId::Hmd);
            } else {
                // The HMD has never been this high above the floor.
                for reference in references {
                    reference.position.y += 0.5;
                }
            }
        };
        let mut estimator = estimator.clone();
        let mut standby = standby(StandbyMethod::Ridge, &last);
        let before = run(&mut standby, &mut estimator, ASLEEP, 5, |_| {});
        let from = before.last().unwrap().1;
        assert!(!from.held);
        let at_us = ASLEEP + 5_000_000;
        for (_, pose) in run(&mut standby, &mut estimator, at_us, 5, stop) {
            assert!(pose.held);
            assert_eq!(
                (pose.position, pose.rotation),
                (from.position, from.rotation)
            );
        }
        let after = run(&mut standby, &mut estimator, at_us + 5_000_000, 20, |_| {});
        assert!(!after[0].1.held);
        assert!((after[0].1.position - from.position).norm() < 1e-9);
        assert!(degrees(after[0].1.rotation, from.rotation) < 1e-6);
        let (at_us, pose) = after.last().unwrap();
        assert!((pose.position - poses(*at_us)[FOOT as usize].0).norm() < 0.01);
    }
}

#[test]
fn a_lost_reference_leaves_the_smaller_subset_and_a_reconnected_one_stays_unused() {
    let (mut estimator, last) = learned(Method::Ridge);
    let mut standby = standby(StandbyMethod::Ridge, &last);
    // Five seconds without one tracker; how many references remain in use.
    let go = |standby: &mut Standby, estimator: &mut Estimator, missing: Option<u32>| {
        let edit = |references: &mut Vec<Reference>| {
            references.retain(|r| missing.is_none_or(|dev| r.id != ReferenceId::Tracker(dev)));
        };
        let (from, position) = (standby.at_us, standby.position);
        let seen = run(standby, estimator, from, 5, edit);
        // Every call connects to another subset at its first pose.
        assert!((seen[0].1.position - position).norm() < 1e-9);
        assert!(seen.iter().all(|(_, pose)| !pose.held));
        (standby.connection.unwrap().mask & !HIP_MASK).count_ones()
    };
    assert_eq!(go(&mut standby, &mut estimator, None), 2);
    assert_eq!(go(&mut standby, &mut estimator, Some(OTHER)), 1);
    // It comes back where the foot has never seen it, so the smaller one stays.
    let mask = standby.connection.unwrap().mask;
    let from = standby.at_us;
    let raised = |references: &mut Vec<Reference>| {
        for reference in references {
            if reference.id == ReferenceId::Tracker(OTHER) {
                reference.position.y += 0.5;
            }
        }
    };
    for (_, pose) in run(&mut standby, &mut estimator, from, 5, raised) {
        assert!(!pose.held);
        assert_eq!(standby.connection.unwrap().mask, mask);
    }
    assert_eq!(go(&mut standby, &mut estimator, None), 2);
    // A reconnected tracker may be worn elsewhere, so its relation is gone.
    estimator.forget_reference(ReferenceId::Tracker(OTHER), standby.at_us);
    assert_eq!(go(&mut standby, &mut estimator, None), 1);
}

/// The references of a body which stays as it was at standby.
fn still(at_us: u64) -> Vec<Reference> {
    let mut references = references(ASLEEP);
    for reference in &mut references {
        reference.at_us = at_us;
    }
    references
}

/// Every visible tracker of a scene, then the standby. `OTHER` may be lost.
fn step_scene(
    standby: &mut Standby,
    estimator: &mut Estimator,
    at_us: u64,
    scene: &[Reference],
) -> StandbyPose {
    for dev in [TORSO, OTHER] {
        let own = scene
            .iter()
            .find(|r| r.id == ReferenceId::Tracker(dev))
            .unwrap();
        let sample = TrackerSample {
            dev,
            at_us,
            status: if own.valid { 2 } else { 4 },
            position: own.position,
            rotation: own.rotation,
            velocity: Vec3::ZERO,
            state: u8::from(!own.valid),
        };
        estimator.step(sample, scene);
    }
    standby.step(estimator, scene, at_us)
}

/// `resume_guard` and `torso_far` leave a tracker out here as in a loss.
#[test]
fn references_left_out_by_the_learning_rules_do_not_move_the_tracker() {
    // How many trackers the model in use reads, and whether it reads the torso.
    let used = |standby: &Standby| {
        let mask = standby.connection.unwrap().mask;
        ((mask & !HIP_MASK).count_ones(), mask & HIP_MASK != 0)
    };
    for rule in [0.0, 1.0] {
        let params = Params {
            // Only the rules may decide which references are used.
            ridge_range_margin: 10.0,
            resume_guard: rule,
            ..Params::default()
        };
        let (mut estimator, last) = learned_with(Method::Ridge, params);
        let mut standby = standby(StandbyMethod::Ridge, &last);
        let mut at_us = ASLEEP;
        // The other foot is lost for two seconds and returns 0.3 m away.
        for (steps, valid, shift) in [(30, true, 0.0), (20, false, 0.0), (30, true, 0.3)] {
            for _ in 0..steps {
                at_us += STEP;
                let mut scene = still(at_us);
                let other = scene.last_mut().unwrap();
                other.valid = valid;
                other.position.x += shift;
                assert!(!step_scene(&mut standby, &mut estimator, at_us, &scene).held);
            }
            let expected = if valid && (shift == 0.0 || rule == 0.0) {
                2
            } else {
                1
            };
            assert_eq!(used(&standby), (expected, true), "{rule} {valid} {shift}");
        }
        assert_eq!(
            estimator.learning_rule_totals().wrong_resumes,
            u64::from(rule == 1.0)
        );
    }
    for rule in [0.0, 1.0] {
        let params = Params {
            ridge_range_margin: 10.0,
            torso_far: rule,
            ..Params::default()
        };
        let (mut estimator, last) = learned_with(Method::Ridge, params);
        let mut standby = standby(StandbyMethod::Ridge, &last);
        let mut at_us = ASLEEP;
        // The HMD is put down 0.6 m further away.
        for (shift, expected) in [
            (0.0, (2, true)),
            (0.6, if rule == 1.0 { (1, false) } else { (2, true) }),
        ] {
            for _ in 0..10 {
                at_us += STEP;
                let mut scene = still(at_us);
                scene[0].position.z += shift;
                assert!(!step_scene(&mut standby, &mut estimator, at_us, &scene).held);
            }
            assert_eq!(used(&standby), expected, "{rule} {shift}");
        }
    }
}

/// `floor_self` limits the height by the foot's own learned poses.
#[test]
fn the_floor_from_learned_poses_also_limits_the_height_after_standby() {
    let lowest = (0..LOST)
        .step_by(STEP as usize)
        .map(|at_us| poses(at_us)[FOOT as usize].0.y)
        .fold(f64::INFINITY, f64::min);
    for rule in [0.0, 1.0] {
        let params = Params {
            floor_self: rule,
            ..Params::default()
        };
        let (mut estimator, last) = learned_with(Method::Ridge, params);
        // It was given far too low, and a controller lies even lower.
        let start = last.position - Vec3::new(0.0, 0.5, 0.0);
        let mut standby = Standby::new(
            FOOT,
            StandbyMethod::Ridge,
            false,
            ASLEEP,
            start,
            last.rotation,
        );
        let mut at_us = ASLEEP;
        let mut height = start.y;
        for _ in 0..3 {
            at_us += STEP;
            let mut scene = still(at_us);
            scene.push(Reference {
                id: ReferenceId::Left,
                position: start - Vec3::new(0.0, 0.5, 0.0),
                ..scene[0]
            });
            let pose = step_scene(&mut standby, &mut estimator, at_us, &scene);
            assert!(!pose.held);
            height = pose.position.y;
        }
        let limit = lowest - Params::default().floor_margin_m;
        assert!(start.y < limit - 0.2);
        if rule == 1.0 {
            assert!(height >= limit - 1e-9, "{height} {limit}");
        } else {
            assert!(height < limit - 0.05, "{height} {limit}");
        }
    }
}

#[test]
fn follow_moves_and_turns_with_the_hmd_over_the_floor() {
    let hmd = |at_us, position, rotation| Reference {
        id: ReferenceId::Hmd,
        at_us,
        position,
        rotation,
        valid: true,
        worn: Some(true),
    };
    let mut estimator = Estimator::default();
    let rotation = Quat::yaw(0.3) * around_x(0.4);
    for torso in [true, false] {
        let mut standby = Standby::new(
            FOOT,
            StandbyMethod::Follow,
            torso,
            0,
            Vec3::new(0.2, 0.9, -0.3),
            rotation,
        );
        // Looking down first must not count as a horizontal turn later.
        let looking = Quat::yaw(0.2) * around_x(-0.6);
        let start = hmd(STEP, Vec3::new(0.0, 1.6, 0.0), looking);
        let first = standby.step(&mut estimator, &[start], STEP);
        assert!((first.position - Vec3::new(0.2, 0.9, -0.3)).norm() < 1e-12);
        assert!(degrees(first.rotation, rotation) < 1e-6);
        let quarter = std::f64::consts::FRAC_PI_2;
        let moved = hmd(
            2 * STEP,
            Vec3::new(1.0, 1.3, 0.0),
            Quat::yaw(0.2 + quarter) * around_x(0.1),
        );
        let second = standby.step(&mut estimator, &[moved], 2 * STEP);
        // (0.2, -0.3) from the HMD becomes (-0.3, -0.2) after a quarter turn.
        let height = if torso { 0.6 } else { 0.9 };
        assert!((second.position - Vec3::new(0.7, height, -0.2)).norm() < 1e-9);
        assert!(degrees(second.rotation, Quat::yaw(quarter) * rotation) < 1e-6);
        assert!(!second.held);
        // The HMD disappears, and comes back where it started.
        let lost = standby.step(&mut estimator, &[], 3 * STEP);
        assert_eq!(
            (lost.position, lost.rotation, lost.held),
            (second.position, second.rotation, true)
        );
        let back = Reference {
            at_us: 4 * STEP,
            ..start
        };
        let back = standby.step(&mut estimator, &[back], 4 * STEP);
        assert!((back.position - first.position).norm() < 1e-9);
        assert!(degrees(back.rotation, rotation) < 1e-6);
    }
}

#[test]
fn rotation_vectors_keep_every_rotation() {
    for rotation in [
        Quat::IDENTITY,
        Quat::yaw(1e-9),
        Quat::yaw(3.0) * around_x(0.2),
        Quat::new(-0.5, 0.5, -0.5, 0.5),
    ] {
        let back = from_vector(to_vector(rotation));
        assert!(degrees(back, rotation) < 1e-6, "{rotation:?}");
        assert!(to_vector(rotation).norm() <= std::f64::consts::PI);
    }
}
