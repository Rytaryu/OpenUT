//! LE-31 acceptance: which tracked poses train the models, when they are
//! solved, and the floor which they give.

use std::sync::OnceLock;

use super::ridge::leg_body as leg;
use super::*;

const TICK: u64 = 100_000;
const TRAINING: u64 = 20_000_000;
/// The body stands still at the start of a cycle.
const START: u64 = 660_000_000;
const LEFT: u32 = leg::LEFT_ANKLE;
const RIGHT: u32 = leg::RIGHT_ANKLE;
const TORSO: u32 = leg::WAIST;
const DEVICES: [u32; 3] = [TORSO, LEFT, RIGHT];

fn configured(params: Params) -> Estimator {
    let mut engine = Estimator::new(params).unwrap();
    engine.set_method(Method::Ridge);
    engine.set_gate(Gate::Turn);
    engine.set_report_tracked(true);
    engine.set_calibrated(true, 0);
    engine
}

fn train(engine: &mut Estimator, seconds: u64, body: impl Fn(u64) -> leg::Body) {
    for tick in 0..seconds * 10 {
        let scene = body(TRAINING + tick * TICK);
        for sample in scene.samples {
            engine.step(sample, &scene.references_for(sample.dev, &[]));
        }
    }
    let parts = engine.parts_status();
    assert_eq!(
        (parts.torso, parts.left, parts.right),
        (Some(TORSO), Some(LEFT), Some(RIGHT))
    );
}

/// Ten minutes of the shared body. The rules are chosen afterwards: only the
/// distance to the torso needs its rule while learning.
fn trained(params: Params) -> Estimator {
    static BASE: OnceLock<Estimator> = OnceLock::new();
    let mut engine = BASE
        .get_or_init(|| {
            let mut engine = configured(Params {
                torso_far: 1.0,
                ..Params::default()
            });
            train(&mut engine, 600, leg::body);
            engine
        })
        .clone();
    engine.params = params;
    engine
}

fn ridge(engine: &Estimator, dev: u32) -> &Ridge {
    engine.trackers[&dev].ridge.as_ref().unwrap()
}

/// Samples in the subset without references, which every sample reaches.
fn learned(engine: &Estimator, dev: u32) -> u64 {
    engine
        .ridge_status(dev)
        .map_or(0, |status| status.subsets[0].samples)
}

fn all_learned(engine: &Estimator) -> [u64; 3] {
    DEVICES.map(|dev| learned(engine, dev))
}

fn output_bits(output: &EstimateOutput) -> ([u64; 6], u8, Phase, Vec<Event>) {
    let (p, v) = (output.position, output.velocity);
    (
        [p.x, p.y, p.z, v.x, v.y, v.z].map(f64::to_bits),
        output.state,
        output.phase,
        output.events.clone(),
    )
}

/// One pose of each tracker of a body which stands still, apart from what the
/// scenario moves.
#[derive(Clone)]
struct Scene {
    status: [i8; 3],
    moved: [Vec3; 3],
    turn: [Quat; 3],
    hmd: Vec3,
    controllers: Vec3,
    /// No pose of these trackers arrives.
    silent: [bool; 3],
}

impl Default for Scene {
    fn default() -> Self {
        Self {
            status: [2; 3],
            moved: [Vec3::ZERO; 3],
            turn: [Quat::IDENTITY; 3],
            hmd: Vec3::ZERO,
            controllers: Vec3::ZERO,
            silent: [false; 3],
        }
    }
}

fn x(metres: f64) -> Vec3 {
    Vec3::new(metres, 0.0, 0.0)
}

/// Scenarios move the left ankle unless they say otherwise. Away from the
/// other foot is negative, which leaves the sides as they are.
fn ankle(metres: f64) -> Scene {
    Scene {
        moved: [Vec3::ZERO, x(metres), Vec3::ZERO],
        ..Scene::default()
    }
}

fn lost(degrees: f64) -> Scene {
    Scene {
        status: [2, 4, 2],
        turn: [
            Quat::IDENTITY,
            leg::rx(degrees.to_radians()),
            Quat::IDENTITY,
        ],
        ..Scene::default()
    }
}

struct Session {
    engine: Estimator,
    at: u64,
}

impl Session {
    fn new(engine: Estimator) -> Self {
        let mut session = Self {
            engine,
            at: START - 6_000_000,
        };
        session.run(6.0, &Scene::default());
        session
    }

    /// The body at this time, with what the scene moves.
    fn body(&self, scene: &Scene) -> leg::Body {
        let mut body = leg::body(START);
        for (k, sample) in body.samples.iter_mut().enumerate() {
            sample.at_us = self.at;
            sample.status = scene.status[k];
            sample.state = u8::from(scene.status[k] != 2);
            sample.position = sample.position + scene.moved[k];
            sample.rotation = sample.rotation * scene.turn[k];
        }
        for reference in &mut body.references {
            reference.at_us = self.at;
            match reference.id {
                ReferenceId::Hmd => reference.position = reference.position + scene.hmd,
                ReferenceId::Tracker(dev) => {
                    let sample = body.samples[dev as usize - 1];
                    reference.position = sample.position;
                    reference.rotation = sample.rotation;
                    reference.valid = sample.status == 2 && !scene.silent[dev as usize - 1];
                }
                _ => reference.position = reference.position + scene.controllers,
            }
        }
        body
    }

    fn step(&mut self, scene: &Scene) -> [Option<EstimateOutput>; 3] {
        self.at += TICK;
        let body = self.body(scene);
        std::array::from_fn(|k| {
            let sample = body.samples[k];
            (!scene.silent[k]).then(|| {
                self.engine
                    .step(sample, &body.references_for(sample.dev, &[]))
            })
        })
    }

    /// The outputs of the left ankle.
    fn run(&mut self, seconds: f64, scene: &Scene) -> Vec<EstimateOutput> {
        (0..(seconds * 10.0).round() as u64)
            .filter_map(|_| self.step(scene)[1].take())
            .collect()
    }

    fn rules(&self) -> LearningRuleStatistics {
        self.engine.learning_rule_totals()
    }
}

// outlier_keep

fn keeping(keep: f64) -> Params {
    Params {
        outlier_keep: keep,
        // The jump itself would leave out five more seconds.
        learn_guard: 0.0,
        ..Params::default()
    }
}

#[test]
fn a_long_run_of_outliers_discards_the_models_only_without_outlier_keep() {
    for keep in [0.0, 1.0] {
        let mut session = Session::new(trained(keeping(keep)));
        // The event of the ridge model needs it to have been used once.
        session.run(0.5, &lost(0.0));
        session.run(2.0, &lost(-20.0));
        session.run(4.0, &Scene::default());
        let before = session.engine.clone();
        let count = learned(&before, LEFT);
        let reference = ReferenceId::Tracker(TORSO);
        let pair = |engine: &Estimator| engine.pair_status(LEFT, reference).unwrap();
        assert!(pair(&before).ready);
        // What the outliers must not reach: the scores, the residual and the
        // sums which a later session reads.
        let quality = |engine: &Estimator| {
            let (pair, status) = (pair(engine), engine.ridge_status(LEFT).unwrap());
            let subsets: Vec<_> = status
                .subsets
                .iter()
                .map(|s| (s.pairs, s.score_m, s.sigma_m))
                .collect();
            let saved = ridge(engine, LEFT).prior_snapshot(&Params {
                prior_min_samples: 1,
                ..Params::default()
            });
            (pair.pairs, pair.score_m, pair.sigma_m, subsets, saved)
        };
        let outliers = |engine: &Estimator| {
            let ridge = engine.ridge_status(LEFT).unwrap().outliers;
            (pair(engine).outliers, ridge)
        };
        let mut resets = Vec::new();
        let mut kept = 0;
        for tick in 0..600_u64 {
            let previous = (keep == 1.0).then(|| session.engine.clone());
            let output = session.step(&ankle(-0.7))[1].take().unwrap();
            resets.extend(
                output
                    .events
                    .iter()
                    .filter(|e| e.kind == EventKind::Reset && e.reason == Some(Reason::Outlier))
                    .map(|e| (tick, e.reference)),
            );
            let Some(previous) = previous else {
                if tick < 100 {
                    assert_eq!(learned(&session.engine, LEFT), count);
                }
                continue;
            };
            // The first ten seconds are left out, up to 10.0 s exactly.
            let late = tick.saturating_sub(100);
            assert_eq!(learned(&session.engine, LEFT), count + late, "{tick}");
            assert_eq!(pair(&session.engine).samples, pair(&before).samples + late);
            let (old, new) = (outliers(&previous), outliers(&session.engine));
            if (new.0, new.1) == (old.0 + 1, old.1 + 1) {
                assert_eq!(quality(&previous), quality(&session.engine), "{tick}");
                kept += u64::from(tick > 100);
            }
        }
        if keep == 0.0 {
            assert!(resets.contains(&(100, Some(ReferenceId::Ridge))));
            assert!(resets.contains(&(100, Some(reference))));
            assert_eq!(learned(&session.engine, LEFT), 499);
            continue;
        }
        assert!(resets.is_empty(), "{resets:?}");
        assert!(kept >= 100, "{kept}");
    }
}

#[test]
fn nine_seconds_of_outliers_are_never_learned() {
    let mut session = Session::new(trained(keeping(1.0)));
    let before = learned(&session.engine, LEFT);
    session.run(9.0, &ankle(-0.7));
    assert_eq!(learned(&session.engine, LEFT), before);
    session.run(1.0, &Scene::default());
    // A new run starts from the beginning.
    session.run(9.0, &ankle(-0.7));
    assert_eq!(learned(&session.engine, LEFT), before + 10);
    assert_eq!(session.rules().long_outliers, 0);
}

fn references(scene: &leg::Body, dev: u32) -> BTreeMap<ReferenceId, Reference> {
    scene
        .references_for(dev, &[])
        .into_iter()
        .map(|r| (r.id, r))
        .collect()
}

#[test]
fn predictions_are_near_the_truth_after_kept_outliers_end() {
    // The ankle of a moving body is 0.7 m away for one whole cycle.
    let mut engine = trained(keeping(1.0));
    let moved = |tick: u64, metres: f64| {
        let mut scene = leg::body(TRAINING + (6000 + tick) * TICK);
        scene.samples[1].position = scene.samples[1].position + x(metres);
        for reference in &mut scene.references {
            if reference.id == ReferenceId::Tracker(LEFT) {
                reference.position = scene.samples[1].position;
            }
        }
        scene
    };
    for tick in 0..600 {
        let scene = moved(tick, -0.7);
        for sample in scene.samples {
            engine.step(sample, &scene.references_for(sample.dev, &[]));
        }
    }
    assert!(engine.learning_rule_statistics(LEFT).long_outliers > 0);
    let mut errors: Vec<_> = (600..1200)
        .map(|tick| {
            let scene = moved(tick, 0.0);
            let refs = references(&scene, LEFT);
            match engine.check_model(&scene.samples[1], &refs) {
                ModelCheck::Error { distance, .. } => distance,
                other => panic!("{other:?}"),
            }
        })
        .collect();
    errors.sort_by(f64::total_cmp);
    assert!(errors[errors.len() / 2] <= 0.1, "{errors:?}");

    // A tracker which is fixed to the HMD has the same error at every pose.
    let mut engine = configured(keeping(1.0));
    let rigid = |tick: u64, metres: f64| {
        let (at_us, t) = (tick * TICK, tick as f64 * 0.1);
        let hmd = Reference {
            id: ReferenceId::Hmd,
            at_us,
            position: Vec3::new(0.1 * (t * 0.2).sin(), 1.6, 0.1 * (t * 0.3).cos()),
            rotation: Quat::IDENTITY,
            valid: true,
            worn: Some(true),
        };
        let sample = TrackerSample {
            position: hmd.position + Vec3::new(0.1 + metres, -0.8, 0.2),
            rotation: Quat::IDENTITY,
            dev: LEFT,
            at_us,
            ..leg::body(0).samples[1]
        };
        (sample, hmd)
    };
    for tick in 0..6600 {
        let (sample, hmd) = rigid(tick, if tick < 6000 { 0.0 } else { 0.7 });
        engine.step(sample, &[hmd]);
    }
    // One run each of the ridge model and of the pair with the HMD.
    assert_eq!(engine.learning_rule_statistics(LEFT).long_outliers, 2);
    for tick in 6600..7200 {
        let (sample, hmd) = rigid(tick, 0.0);
        let refs = BTreeMap::from([(hmd.id, hmd)]);
        let ModelCheck::Error { distance, .. } = engine.check_model(&sample, &refs) else {
            panic!("the ridge model survived");
        };
        let (_, pair) = best_pair(&engine.trackers[&LEFT], &refs, &engine.params).unwrap();
        let joint = model::predict(pair.theta(), &hmd, sample.rotation);
        assert!(distance <= 0.1, "ridge {tick}: {distance}");
        assert!((sample.position - joint).norm() <= 0.1, "pair {tick}");
    }
}

// loss_solve

fn coefficients(engine: &Estimator) -> BTreeMap<u8, Vec<[f64; 3]>> {
    let status = engine.ridge_status(LEFT).unwrap();
    status
        .subsets
        .into_iter()
        .map(|s| (s.mask, s.coefficients))
        .collect()
}

#[test]
fn a_loss_refreshes_each_usable_subset_once_after_sending() {
    for torso_silent in [false, true] {
        let mut session = Session::new(trained(Params {
            loss_solve: 1.0,
            ..Params::default()
        }));
        let hidden = |degrees| Scene {
            silent: [torso_silent, false, false],
            ..lost(degrees)
        };
        let status = |engine: &Estimator| engine.ridge_status(LEFT).unwrap();
        let mut refreshed = Vec::new();
        let mut frozen = None;
        for tick in 0..20 {
            let before = session.engine.clone();
            // The first pose holds, and every later one has turned.
            let scene = hidden(if tick == 0 { 0.0 } else { -20.0 });
            let mut probe = Session {
                engine: before.clone(),
                at: session.at,
            };
            probe.engine.params.loss_solve = 0.0;
            probe.step(&scene);
            assert_eq!(
                coefficients(&probe.engine),
                coefficients(&before),
                "sending and the rule being off leave every solution alone"
            );
            session.step(&scene);
            let solved = status(&session.engine).solves - status(&before).solves;
            let changed: Vec<_> = coefficients(&before)
                .into_iter()
                .zip(coefficients(&session.engine))
                .filter(|(old, new)| old != new)
                .map(|((mask, _), _)| mask)
                .collect();
            assert!(solved <= 1);
            assert_eq!(changed.len() as u64, solved, "{tick}");
            refreshed.extend(changed);
            if tick > 0 {
                let active = &session.engine.trackers[&LEFT].ridge_active;
                let active = format!("{:?}", active.as_ref().unwrap().model);
                assert_eq!(*frozen.get_or_insert(active.clone()), active, "{tick}");
            }
        }
        // Slot 1 is the torso, slot 2 the other foot, and 16 the hip frame. The
        // order is the one of the choice; a subset which was just solved at
        // the last sample is skipped.
        let order: &[u8] = if torso_silent {
            &[2, 0]
        } else {
            &[19, 3, 17, 1, 2, 0]
        };
        let expected: Vec<_> = order
            .iter()
            .copied()
            .filter(|mask| refreshed.contains(mask))
            .collect();
        assert_eq!(refreshed, expected);
        assert!(refreshed.len() + 2 >= order.len(), "{refreshed:?}");
        assert_eq!(refreshed[0], order[0]);
    }
}

// torso_far

fn far(metres: f64) -> Scene {
    Scene {
        hmd: x(metres),
        ..Scene::default()
    }
}

fn watching_torso() -> Params {
    Params {
        torso_far: 1.0,
        ..Params::default()
    }
}

/// The pair with a controller learns even while the HMD is implausible.
fn controller_samples(engine: &Estimator) -> [u64; 3] {
    DEVICES.map(|dev| {
        let pair = engine.pair_status(dev, ReferenceId::Left);
        pair.map_or(0, |pair| pair.samples)
    })
}

#[test]
fn an_hmd_away_from_the_torso_stops_the_learning_of_all_three_for_five_seconds() {
    let mut session = Session::new(trained(watching_torso()));
    let before = (
        all_learned(&session.engine),
        controller_samples(&session.engine),
    );
    let distances = format!("{:?}", session.engine.torso_distance);
    let count = distances.split("far").next().unwrap().to_owned();
    for _ in 0..80 {
        session.step(&far(1.0));
        let now = (
            all_learned(&session.engine),
            controller_samples(&session.engine),
        );
        assert_eq!(now, before);
        // The poses beyond the limit do not move the limit.
        assert!(format!("{:?}", session.engine.torso_distance).starts_with(&count));
        for dev in [LEFT, RIGHT] {
            // Slot 1 is the torso of both feet, and 16 depends on it.
            session.step(&far(1.0));
            let mask = session
                .engine
                .diagnostics(dev)
                .unwrap()
                .ridge_available_mask;
            assert_eq!(mask.unwrap() & (1 | ridge::HIP_MASK), 0);
        }
    }
    let far_us = session.engine.learning_rule_statistics(TORSO).torso_far_us;
    assert_eq!(far_us, (80 * 3 - 1) * TICK);
    // The exclusion was extended up to the last far pose.
    for tick in 1..=60 {
        session.step(&Scene::default());
        let resumed = all_learned(&session.engine) != before.0;
        assert_eq!(resumed, tick >= 50, "{tick}");
    }
    let resumed = all_learned(&session.engine);
    assert_eq!(resumed, before.0.map(|samples| samples + 11));

    // The rule is off by default.
    let mut session = Session::new(trained(Params::default()));
    let before = controller_samples(&session.engine);
    session.run(3.0, &far(1.0));
    let after = controller_samples(&session.engine);
    assert_eq!(after, before.map(|samples| samples + 30));
}

#[test]
fn the_distance_needs_a_minute_of_samples_and_all_three_parts() {
    for (seconds, active) in [(59.9, false), (60.0, true)] {
        let mut session = Session::new(trained(watching_torso()));
        session.engine.torso_distance = TorsoDistance::default();
        session.run(seconds, &Scene::default());
        let before = controller_samples(&session.engine);
        session.run(1.0, &far(1.0));
        let after = controller_samples(&session.engine);
        assert_eq!(after == before, active, "{seconds}");
    }
    let mut session = Session::new(trained(watching_torso()));
    session
        .engine
        .reset_tracker(RIGHT, Reason::Reconnect, session.at);
    let before = controller_samples(&session.engine)[0];
    session.run(1.0, &far(1.0));
    assert_eq!(controller_samples(&session.engine)[0], before + 10);
}

#[test]
fn a_worn_hmd_at_a_new_distance_starts_the_distance_again() {
    // A worn HMD moves; one which lies on a desk does not.
    for (sway, resumes) in [(0.06, true), (0.0, false)] {
        let mut session = Session::new(trained(watching_torso()));
        let before = controller_samples(&session.engine);
        for tick in 0..=900 {
            session.step(&far(1.0 + if tick % 20 < 10 { 0.0 } else { sway }));
            let after = controller_samples(&session.engine);
            assert_eq!(after != before, resumes && tick >= 300, "{sway} {tick}");
        }
        let learned = u64::from(resumes) * 601;
        assert_eq!(
            controller_samples(&session.engine),
            before.map(|samples| samples + learned)
        );
    }
}

// floor_self

fn own_floor() -> Params {
    Params {
        floor_self: 1.0,
        ..Params::default()
    }
}

/// The lowest height of each tracker in the training, after settling.
fn lowest(seconds: u64, body: impl Fn(u64) -> leg::Body) -> [f64; 3] {
    (10..seconds * 10).fold([f64::INFINITY; 3], |lowest, tick| {
        let scene = body(TRAINING + tick * TICK);
        std::array::from_fn(|k| lowest[k].min(scene.samples[k].position.y))
    })
}

#[test]
fn a_floor_from_learned_poses_ignores_controllers_and_runaways() {
    let expected = lowest(600, leg::body);
    let all = expected.into_iter().fold(f64::INFINITY, f64::min);
    assert!(all < expected[0]);
    let mut session = Session::new(trained(own_floor()));
    let check = |engine: &Estimator| {
        assert_eq!(engine.floor_for(LEFT), Some(expected[1]));
        assert_eq!(engine.floor_for(RIGHT), Some(expected[2]));
        // The torso may lie down as low as the feet already are.
        assert_eq!(engine.floor_for(TORSO), Some(all));
    };
    check(&session.engine);
    let low = Vec3::new(0.0, -1.9, 0.0);
    session.run(
        2.0,
        &Scene {
            controllers: low,
            ..Scene::default()
        },
    );
    assert!(session.engine.floor.unwrap() < -0.4);
    check(&session.engine);
    session.run(
        2.0,
        &Scene {
            moved: [Vec3::ZERO, Vec3::ZERO, Vec3::new(0.0, -4.0, 0.0)],
            ..Scene::default()
        },
    );
    assert!(session.engine.floor.unwrap() < -3.9);
    check(&session.engine);

    // Everything the left ankle can follow is now 1 m lower.
    let sunk = |degrees| Scene {
        moved: [Vec3::new(0.0, -1.0, 0.0); 3],
        hmd: Vec3::new(0.0, -1.0, 0.0),
        ..lost(degrees)
    };
    for own in [1.0, 0.0] {
        let mut session = Session {
            engine: session.engine.clone(),
            at: session.at,
        };
        session.engine.params.floor_self = own;
        session.run(0.2, &lost(0.0));
        let height = session.run(4.0, &sunk(-20.0)).pop().unwrap().position.y;
        if own == 1.0 {
            assert_eq!(height, expected[1] - 0.05);
        } else {
            assert!(height < expected[1] - 0.5, "{height}");
        }
    }

    // Discarding the models discards the height too.
    session
        .engine
        .reset_tracker(LEFT, Reason::Reconnect, session.at);
    assert!(session.engine.trackers[&LEFT].ridge.is_none());
    assert_eq!(session.engine.floor_for(LEFT), session.engine.floor);
}

#[test]
fn the_earlier_floor_stays_without_enough_samples_or_parts() {
    // 599 samples after the settling second, although the parts are known.
    for (samples, enough) in [(599, false), (600, true)] {
        let mut engine = configured(own_floor());
        for tick in 0..samples + 10 {
            let scene = leg::body(TRAINING + tick * TICK);
            for sample in scene.samples {
                engine.step(sample, &scene.references_for(sample.dev, &[]));
            }
        }
        assert!(engine.known_torso().is_some());
        assert_eq!(all_learned(&engine), [samples; 3]);
        // An unmistakable earlier floor.
        engine.observe_floor(-3.0);
        for dev in DEVICES {
            assert_eq!(
                engine.floor_for(dev) != Some(-3.0),
                enough,
                "{samples} {dev}"
            );
        }
    }

    // Two trackers never get parts.
    let mut engine = configured(own_floor());
    engine.observe_floor(-3.0);
    for tick in 0..900 {
        let scene = leg::body(TRAINING + tick * TICK);
        for sample in &scene.samples[..2] {
            engine.step(*sample, &scene.references_for(sample.dev, &[RIGHT]));
        }
    }
    assert!(learned(&engine, TORSO) >= 600);
    assert_eq!(engine.floor_for(TORSO), Some(-3.0));
    assert_eq!(engine.floor_for(LEFT), Some(-3.0));

    // Losing the parts brings the earlier floor back.
    let mut engine = trained(own_floor());
    engine.observe_floor(-3.0);
    assert_ne!(engine.floor_for(TORSO), Some(-3.0));
    engine.disconnect_tracker(RIGHT, START);
    assert_eq!(engine.floor_for(TORSO), Some(-3.0));
    assert_eq!(engine.floor_for(LEFT), Some(-3.0));
}

/// The shared body with the torso tracker further up the trunk.
fn wearing(chest: bool, at_us: u64) -> leg::Body {
    place_torso(leg::body(at_us), chest)
}

fn place_torso(mut scene: leg::Body, chest: bool) -> leg::Body {
    if chest {
        let torso = &mut scene.samples[0];
        torso.position = torso.position + torso.rotation.rotate(Vec3::new(0.0, 0.30, 0.0));
        for reference in &mut scene.references {
            if reference.id == ReferenceId::Tracker(TORSO) {
                reference.position = scene.samples[0].position;
            }
        }
    }
    scene
}

/// From sitting at `START + 35 s` to lying on the back in five seconds, with
/// the feet on the floor all the time.
fn lying_down(elapsed: f64, at_us: u64) -> leg::Body {
    let mut scene = leg::body(START + 35_000_000);
    let u = (elapsed / 5.0).clamp(0.0, 1.0);
    let u = u * u * (3.0 - 2.0 * u);
    let sitting = scene.samples[0];
    let facing = Quat::yaw(0.7 * ((START as f64 / 1e6 + 35.0) * 0.017).sin());
    let rotation = facing * leg::rx((10.0 + 80.0 * u).to_radians());
    let pelvis = sitting.position + Vec3::new(0.0, (0.15 - sitting.position.y) * u, 0.0);
    scene.samples[0].position = pelvis;
    scene.samples[0].rotation = rotation;
    for sample in &mut scene.samples {
        sample.at_us = at_us;
    }
    for reference in &mut scene.references {
        reference.at_us = at_us;
        match reference.id {
            ReferenceId::Hmd => {
                reference.position = pelvis + rotation.rotate(Vec3::new(0.0, 0.72, 0.0));
                reference.rotation = rotation;
            }
            ReferenceId::Tracker(TORSO) => {
                reference.position = pelvis;
                reference.rotation = rotation;
            }
            _ => {}
        }
    }
    scene
}

#[test]
fn a_torso_which_only_stood_and_sat_can_lie_down_during_a_loss() {
    for chest in [false, true] {
        let mut base = configured(Params::default());
        base.observe_floor(0.0);
        train(&mut base, 180, |at_us| wearing(chest, at_us));
        // Keep the cycle, up to sitting still.
        let mut at = TRAINING + 180_000_000;
        while (at / 1_000_000) % 60 != 35 {
            let scene = wearing(chest, at);
            for sample in scene.samples {
                base.step(sample, &scene.references_for(sample.dev, &[]));
            }
            at += TICK;
        }
        let seated = lowest(180, |at_us| wearing(chest, at_us))[0];
        let feet = [LEFT, RIGHT].map(|dev| ridge(&base, dev).lowest_height());
        assert!(feet.iter().flatten().all(|&foot| foot < seated - 0.2));
        for all in [false, true] {
            let run = |own: f64| {
                let mut engine = base.clone();
                engine.params.floor_self = own;
                let mut heights = Vec::new();
                for tick in 0..300 {
                    let elapsed = tick as f64 * 0.1;
                    let mut scene = place_torso(lying_down(elapsed, at + tick * TICK), chest);
                    let hidden: &[u32] = if all { &DEVICES } else { &[TORSO] };
                    for sample in &mut scene.samples {
                        if hidden.contains(&sample.dev) {
                            sample.status = 4;
                            sample.state = 1;
                        }
                    }
                    for sample in scene.samples {
                        let refs = scene.references_for(sample.dev, hidden);
                        let output = engine.step(sample, &refs);
                        if sample.dev == TORSO {
                            heights.push(output.position.y);
                        }
                    }
                }
                heights
            };
            let (own, earlier) = (run(1.0), run(0.0));
            for (a, b) in own.iter().zip(&earlier) {
                assert!((a - b).abs() <= 0.001, "{chest} {all}: {a} {b}");
            }
            // Its own lowest pose would have stopped it here.
            let end = own.last().unwrap();
            assert!(*end < seated - 0.05 - 0.2, "{chest} {all}: {end} {seated}");
        }
    }
}

// resume_guard

fn guarding() -> Params {
    Params {
        resume_guard: 1.0,
        ..Params::default()
    }
}

const SILENT: [bool; 3] = [false, true, false];

/// The left ankle is lost without turning, and returns `metres` away.
fn returned(params: Params, lost_s: f64, during: &Scene, after: &Scene) -> Session {
    let mut session = Session::new(trained(params));
    session.run(lost_s, during);
    // The blend and one second of settled tracking.
    session.run(3.0, after);
    session
}

fn suspected(session: &Session) -> bool {
    session.engine.misplaced(LEFT)
}

#[test]
fn a_wrong_resume_is_neither_learned_nor_used_and_changes_no_output() {
    let mut session = Session::new(trained(guarding()));
    let mut plain = Session::new(trained(Params::default()));
    let before = [&session, &plain].map(|s| learned(&s.engine, LEFT));
    for scene in [lost(0.0), ankle(-0.4)] {
        for _ in 0..60 {
            let (a, b) = (session.step(&scene), plain.step(&scene));
            for (a, b) in a.iter().flatten().zip(b.iter().flatten()) {
                assert_eq!(output_bits(a), output_bits(b));
            }
            // It is found once tracking has lasted a second.
            assert_eq!(suspected(&session), session.at >= START + 7_100_000);
        }
    }
    let status = session.engine.parts_status();
    let slot = session
        .engine
        .pair_status(RIGHT, ReferenceId::Tracker(LEFT));
    let others = learned(&session.engine, RIGHT);
    for _ in 0..100 {
        let (a, b) = (session.step(&ankle(-0.4)), plain.step(&ankle(-0.4)));
        for (a, b) in a.iter().flatten().zip(b.iter().flatten()) {
            assert_eq!(output_bits(a), output_bits(b));
        }
        assert!(suspected(&session));
        for dev in [TORSO, RIGHT] {
            // The left ankle has the last slot of both.
            let mask = |s: &Session| s.engine.diagnostics(dev).unwrap().ridge_available_mask;
            let (guarded, plain) = (mask(&session).unwrap(), mask(&plain).unwrap());
            assert_ne!(guarded, plain);
            assert_eq!(guarded | plain, plain);
        }
    }
    assert_eq!(learned(&session.engine, LEFT), before[0]);
    // An error of 0.4 m is not an outlier, so the models would follow it.
    assert_eq!(learned(&plain.engine, LEFT), before[1] + 150);
    // Nobody votes on the parts or learns from this position, but the other
    // trackers go on learning.
    assert_eq!(session.engine.parts_status(), status);
    assert!(plain.engine.parts_status().torso_votes > status.torso_votes);
    assert_eq!(
        session
            .engine
            .pair_status(RIGHT, ReferenceId::Tracker(LEFT)),
        slot
    );
    assert_eq!(learned(&session.engine, RIGHT), others + 100);
    // Its own pose cannot vote either when it comes first in a second.
    for (session, votes) in [(&session, 0), (&plain, 1)] {
        let before = session.engine.parts_status().torso_votes;
        let mut scene = leg::body(START);
        for sample in &mut scene.samples {
            sample.at_us = session.at + 1_000_000;
        }
        for reference in &mut scene.references {
            reference.at_us = session.at + 1_000_000;
        }
        let refs = scene.references_for(LEFT, &[]);
        let mut engine = session.engine.clone();
        engine.step(scene.samples[1], &refs);
        assert_eq!(engine.parts_status().torso_votes, before + votes);
    }
    // One entry for the app log.
    let entries = session.engine.take_wrong_resumes();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].dev, LEFT);
    assert_eq!(session.rules().wrong_resumes, 1);
    assert!(plain.engine.take_wrong_resumes().is_empty());
}

#[test]
fn a_wrong_resume_needs_a_move_without_a_turn_while_the_rest_is_still() {
    let hit = |lost_s: f64, during: &Scene, after: &Scene| {
        suspected(&returned(guarding(), lost_s, during, after))
    };
    assert!(hit(6.0, &lost(0.0), &ankle(-0.5)));
    assert!(hit(6.0, &lost(0.0), &ankle(-0.21)));
    assert!(!hit(6.0, &lost(0.0), &ankle(-0.15)));
    // Another distance.
    let near = Params {
        resume_jump_m: 0.1,
        ..guarding()
    };
    assert!(suspected(&returned(near, 6.0, &lost(0.0), &ankle(-0.15))));
    // The IMU reports during a loss distinguish a physical turn from a snap on return.
    let turned = |degrees| Scene {
        turn: lost(degrees).turn,
        ..ankle(-0.5)
    };
    assert!(hit(6.0, &lost(0.0), &turned(-8.0)));
    assert!(hit(6.0, &lost(0.0), &turned(-20.0)));
    assert!(hit(6.0, &lost(-8.0), &ankle(-0.5)));
    assert!(!hit(6.0, &lost(-12.0), &ankle(-0.5)));
    assert!(!hit(
        6.0,
        &Scene {
            silent: SILENT,
            ..Scene::default()
        },
        &turned(-12.0)
    ));
    // Something else moved. Controllers do not count.
    let elsewhere = |hmd, torso, controllers| Scene {
        hmd: x(hmd),
        moved: [x(torso), x(-0.5), Vec3::ZERO],
        controllers: x(controllers),
        ..Scene::default()
    };
    assert!(hit(6.0, &lost(0.0), &elsewhere(0.09, 0.09, 1.0)));
    assert!(!hit(6.0, &lost(0.0), &elsewhere(0.2, 0.0, 0.0)));
    assert!(!hit(6.0, &lost(0.0), &elsewhere(0.0, 0.2, 0.0)));
    // At most a minute.
    assert!(hit(60.0, &lost(0.0), &ankle(-0.5)));
    assert!(!hit(60.1, &lost(0.0), &ankle(-0.5)));
    // Tracking which lasts less than a second does not end the loss.
    let mut session = Session::new(trained(guarding()));
    session.run(3.0, &lost(0.0));
    session.run(0.5, &ankle(-0.5));
    session.run(1.0, &lost(0.0));
    session.run(3.0, &ankle(-0.5));
    assert!(suspected(&session));
    // Nothing to compare with.
    let mut session = Session::new(trained(guarding()));
    let hmd = |valid: bool| Reference {
        valid,
        ..leg::body(START).references[0]
    };
    for (comparable, expected) in [(true, true), (false, false)] {
        let mut engine = session.engine.clone();
        for tick in 1..=100_u64 {
            let mut sample = leg::body(START).samples[1];
            sample.at_us = session.at + tick * TICK;
            if tick <= 60 {
                sample.status = 4;
            } else {
                sample.position = sample.position + x(-0.5);
            }
            let reference = Reference {
                at_us: sample.at_us,
                ..hmd(comparable || tick <= 60)
            };
            engine.step(sample, &[reference]);
        }
        assert_eq!(engine.misplaced(LEFT), expected);
    }
    session.run(1.0, &Scene::default());
    assert!(!suspected(&session));
}

#[test]
fn gaps_and_reconnects_are_losses_too() {
    let silent = Scene {
        silent: SILENT,
        ..Scene::default()
    };
    // Poses which only pause: the first second after it is not learned.
    let mut session = Session::new(trained(guarding()));
    let before = learned(&session.engine, LEFT);
    session.run(6.0, &silent);
    session.run(3.0, &ankle(-0.5));
    assert!(suspected(&session));
    assert_eq!(learned(&session.engine, LEFT), before);
    // The same pause at an unchanged position ends after that second.
    let mut session = Session::new(trained(guarding()));
    session.run(6.0, &silent);
    session.run(3.0, &Scene::default());
    assert!(!suspected(&session));
    assert_eq!(learned(&session.engine, LEFT), before + 20);
    // Shorter pauses are the ordinary jitter of the reports.
    let mut session = Session::new(trained(guarding()));
    session.run(0.8, &silent);
    session.run(1.0, &Scene::default());
    assert_eq!(learned(&session.engine, LEFT), before + 10);

    // A reconnect has no model, so the exclusion ends after a minute.
    for disconnect in [true, false] {
        let mut session = Session::new(trained(guarding()));
        if disconnect {
            session.engine.disconnect_tracker(LEFT, session.at);
        } else {
            session
                .engine
                .reset_tracker(LEFT, Reason::Reconnect, session.at);
        }
        session.run(6.0, &silent);
        session.run(1.0, &ankle(-0.5));
        assert!(!suspected(&session));
        session.run(0.1, &ankle(-0.5));
        assert!(suspected(&session));
        session.run(59.9, &ankle(-0.5));
        assert!(suspected(&session));
        assert_eq!(learned(&session.engine, LEFT), 0);
        session.run(0.1, &ankle(-0.5));
        assert!(!suspected(&session));
        assert_eq!(learned(&session.engine, LEFT), 1);
    }
}

#[test]
fn a_wrong_resume_ends_with_the_next_right_one_the_model_or_a_jump() {
    let wrong = || {
        let session = returned(guarding(), 6.0, &lost(0.0), &ankle(-0.5));
        assert!(suspected(&session));
        session
    };
    // The next loss returns to the first position, or to the wrong one again.
    let mut session = wrong();
    let mut still = lost(0.0);
    still.moved = ankle(-0.5).moved;
    session.run(2.0, &still);
    session.run(3.0, &Scene::default());
    assert!(!suspected(&session));
    let mut session = wrong();
    session.run(2.0, &still);
    session.run(3.0, &ankle(-0.5));
    assert!(suspected(&session));
    assert_eq!(session.rules().wrong_resumes, 1);

    // It slides back, and one hundred samples in a row agree with the model.
    let mut session = wrong();
    for step in 1..5 {
        session.run(0.1, &ankle(-0.5 + 0.1 * f64::from(step)));
    }
    session.run(5.0, &Scene::default());
    session.run(0.1, &ankle(-0.19));
    session.run(9.9, &Scene::default());
    assert!(
        suspected(&session),
        "the disagreement started the count again"
    );
    session.run(0.1, &Scene::default());
    assert!(!suspected(&session));

    // It jumps back: five seconds are left out like after any jump.
    for guard in [1.0, 0.0] {
        let mut session = wrong();
        session.engine.params.learn_guard = guard;
        let before = learned(&session.engine, LEFT);
        session.run(5.0, &Scene::default());
        assert!(suspected(&session));
        assert_eq!(learned(&session.engine, LEFT), before);
        session.run(0.1, &Scene::default());
        assert!(!suspected(&session));
        assert_eq!(learned(&session.engine, LEFT), before + 1);
    }

    // The five-second jump timer also expires while it is lost again.
    let mut session = wrong();
    session.engine.enable_resume_reports();
    session.run(0.1, &Scene::default());
    session.run(4.9, &lost(0.0));
    assert!(suspected(&session));
    session.run(0.1, &lost(0.0));
    assert!(!suspected(&session));
    assert_eq!(
        session.engine.take_resume_reports()[0].ended,
        ResumeEnd::Jumped
    );

    // Without a reason to trust it, the model keeps it out.
    let mut session = wrong();
    session.run(90.0, &ankle(-0.5));
    assert!(suspected(&session));
}

#[test]
fn a_new_space_or_state_three_forgets_the_position_before_a_loss() {
    for change in 0..4 {
        let mut session = Session::new(trained(guarding()));
        let at = session.at;
        match change {
            0 => {
                session.engine.reset_all(Reason::SpaceChange, at);
            }
            1 => {
                session.engine.set_calibrated(false, at);
                session.engine.set_calibrated(true, at);
            }
            2 => {
                session.run(1.0, &{
                    let mut scene = lost(0.0);
                    scene.status[1] = 3;
                    scene
                });
            }
            _ => {
                session.engine.reset_tracker(LEFT, Reason::State3, at);
            }
        }
        session.run(6.0, &lost(0.0));
        session.run(3.0, &ankle(-0.5));
        assert!(!suspected(&session), "{change}");
    }
}

#[test]
fn a_host_change_keeps_the_learning_but_forgets_the_position_before_it() {
    let restart = |after_s: f64| {
        let mut session = Session::new(trained(guarding()));
        let before = learned(&session.engine, LEFT);
        session.engine.host_changed(LEFT, session.at);
        session.run(after_s, &Scene::default());
        let mut state_three = lost(0.0);
        state_three.status[1] = 3;
        session.run(1.0, &state_three);
        // Neither state 3 nor the state 4 after it is learned.
        session.run(6.0, &lost(0.0));
        (session, before)
    };
    // The learning goes on where it stopped, after a second of tracking.
    let (mut session, before) = restart(5.0);
    assert_eq!(session.engine.take_role_restarts().len(), 1);
    assert_eq!(learned(&session.engine, LEFT), before + 50);
    session.run(3.0, &Scene::default());
    assert!(learned(&session.engine, LEFT) > before + 50);
    // The next loss is compared with the position after the restart.
    session.run(6.0, &lost(0.0));
    session.run(3.0, &ankle(-0.5));
    assert!(suspected(&session));

    // Another position after the restart itself is not suspected, just as
    // after a state 3 which discards the learning.
    for (after_s, kept) in [(5.0, true), (25.0, false)] {
        let (mut session, _) = restart(after_s);
        assert_eq!(session.engine.take_role_restarts().len(), usize::from(kept));
        assert_eq!(learned(&session.engine, LEFT) > 0, kept);
        session.run(3.0, &ankle(-0.5));
        assert!(!suspected(&session), "{after_s}");
        assert_eq!(session.rules().wrong_resumes, 0);
    }

    // A tracker which is already left out is trusted again, too.
    let mut session = returned(guarding(), 6.0, &lost(0.0), &ankle(-0.5));
    assert!(suspected(&session));
    session.engine.host_changed(LEFT, session.at);
    let mut state_three = ankle(-0.5);
    state_three.status[1] = 3;
    session.run(0.1, &state_three);
    assert!(!suspected(&session));
}

// LE-37: which side is wrong and when an ongoing episode ends.

fn raised_torso(height: f64) -> Scene {
    Scene {
        moved: [Vec3::new(0.0, height, 0.0), Vec3::ZERO, Vec3::ZERO],
        ..Scene::default()
    }
}

fn torso_loss() -> Scene {
    Scene {
        status: [4, 2, 2],
        ..Scene::default()
    }
}

fn confirmed_torso() -> Session {
    let mut session = Session::new(trained(guarding()));
    session.engine.enable_resume_reports();
    session.run(3.0, &torso_loss());
    session.run(12.0, &raised_torso(0.27));
    let entries = session.engine.take_resume_log_updates();
    assert_eq!(
        entries.iter().map(|event| event.side).collect::<Vec<_>>(),
        [
            super::super::ResumeSide::Undecided,
            super::super::ResumeSide::Misplaced
        ],
        "{entries:?}",
    );
    assert_eq!(entries[0].dev, TORSO);
    assert!((entries[0].jump_m - 0.27).abs() < 1e-7);
    session
}

#[test]
fn a_moving_or_repeated_still_return_does_not_replace_the_original_anchor() {
    let right = Scene::default();
    let wrong = raised_torso(0.27);
    let mut session = confirmed_torso();
    let mut moving_loss = torso_loss();
    moving_loss.hmd = x(0.5);
    let moving_back = Scene {
        hmd: x(0.5),
        ..wrong.clone()
    };
    session.run(3.0, &moving_loss);
    session.run(2.0, &moving_back);
    assert!(session.engine.misplaced(TORSO));
    let still_loss = torso_loss();
    for _ in 0..2 {
        session.run(0.5, &still_loss);
        session.run(2.0, &wrong);
        assert!(session.engine.misplaced(TORSO));
    }
    assert!(session.engine.take_wrong_resumes().is_empty());
    session.run(0.5, &still_loss);
    session.run(2.0, &right);
    assert!(!session.engine.misplaced(TORSO));
    let reports = session.engine.take_resume_reports();
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].ended, ResumeEnd::Returned);
    assert!(reports[0].misplaced_s > 9.0);
    assert_eq!(
        session.engine.learning_rule_statistics(TORSO).wrong_resumes,
        1
    );

    // Movement on the second loss is also insufficient to clear an
    // undecided suspicion before its hundredth usable sample.
    let mut undecided = Session::new(trained(guarding()));
    undecided.run(0.5, &still_loss);
    undecided.run(2.0, &wrong);
    undecided.run(3.0, &moving_loss);
    undecided.run(2.0, &moving_back);
    assert!(undecided.engine.misplaced(TORSO));
    assert_eq!(undecided.engine.take_wrong_resumes().len(), 1);
}

#[test]
fn the_earlier_wrong_pose_is_distinguished_after_a_long_loss() {
    let mut session = Session::new(trained(guarding()));
    session.engine.enable_resume_reports();
    // The learned body is correct. The final minute before the loss has the
    // offset; even a loss longer than the past-residual window keeps evidence.
    session.run(1200.0, &Scene::default());
    session.run(60.0, &raised_torso(0.27));
    session.run(13.0, &torso_loss());
    let before = learned(&session.engine, TORSO);
    session.run(12.0, &Scene::default());
    assert!(!session.engine.misplaced(TORSO));
    let reports = session.engine.take_resume_reports();
    assert_eq!(reports.len(), 1, "{reports:?}");
    let report = reports[0];
    assert_eq!(
        report.entry.side,
        super::super::ResumeSide::WasWrong,
        "{report:?}"
    );
    assert_eq!(report.ended, ResumeEnd::Agreed);
    assert!(report.before_m.unwrap() > 0.15, "{report:?}");
    assert!(report.after_m.unwrap() < report.before_m.unwrap() / 2.0);
    assert!(learned(&session.engine, TORSO) > before);
}

#[test]
fn post_return_evidence_resumes_after_an_intervening_loss() {
    let mut session = Session::new(trained(guarding()));
    session.engine.enable_resume_reports();
    let lost = torso_loss();
    let wrong = raised_torso(0.27);
    session.run(0.5, &lost);
    session.run(6.0, &wrong);
    session.run(3.0, &lost);
    session.run(6.2, &wrong);
    // Neither stretch alone is long enough; together they classify.
    let updates = session.engine.take_resume_log_updates();
    assert_eq!(updates.len(), 2, "{updates:?}");
    assert_eq!(updates[1].side, super::super::ResumeSide::Misplaced);
    assert_eq!(
        session.engine.learning_rule_statistics(TORSO).wrong_resumes,
        1
    );
}

#[test]
fn a_confirmed_error_ignores_a_jump_and_ends_on_model_agreement_or_reset() {
    let mut session = confirmed_torso();
    session.run(5.2, &raised_torso(0.55));
    assert!(session.engine.misplaced(TORSO));
    assert!(session.engine.take_resume_reports().is_empty());
    session.run(10.0, &Scene::default());
    let reports = session.engine.take_resume_reports();
    assert_eq!(reports[0].ended, ResumeEnd::Agreed);
    assert!(!session.engine.misplaced(TORSO));

    for reason in [
        Reason::SpaceChange,
        Reason::Calibration,
        Reason::Reconnect,
        Reason::State3,
    ] {
        let mut session = confirmed_torso();
        match reason {
            Reason::SpaceChange | Reason::Calibration => {
                session.engine.reset_all(reason, session.at);
            }
            Reason::State3 => {
                let mut state_three = raised_torso(0.27);
                state_three.status[0] = 3;
                session.run(0.1, &state_three);
            }
            _ => {
                session.engine.disconnect_tracker(TORSO, session.at);
            }
        }
        assert!(!session.engine.misplaced(TORSO), "{reason:?}");
        assert_eq!(
            session.engine.take_resume_reports()[0].ended,
            if reason == Reason::Reconnect {
                ResumeEnd::Reconnect
            } else {
                ResumeEnd::Reset
            },
        );
    }
    let mut session = confirmed_torso();
    // Advance the clock directly: the deadline is time, not sample count.
    session.at += 1_800_000_000;
    session.run(0.1, &raised_torso(0.27));
    assert!(!session.engine.misplaced(TORSO));
    assert_eq!(
        session.engine.take_resume_reports()[0].ended,
        ResumeEnd::Timeout
    );
}

#[test]
fn an_untrained_suspicion_expires_even_during_another_loss() {
    let mut session = Session::new(configured(guarding()));
    session.engine.enable_resume_reports();
    let mut lost = torso_loss();
    session.run(0.5, &lost);
    session.run(1.5, &raised_torso(0.27));
    assert!(session.engine.misplaced(TORSO));
    lost.moved = raised_torso(0.27).moved;
    session.run(59.6, &lost);
    assert!(!session.engine.misplaced(TORSO));
    let reports = session.engine.take_resume_reports();
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].entry.side, super::super::ResumeSide::NoModel);
    assert_eq!(reports[0].ended, ResumeEnd::NoModel);
    assert_eq!(reports[0].suspect_s, 60.0);
    session.run(2.0, &raised_torso(0.27));
    assert_eq!(
        session.engine.learning_rule_statistics(TORSO).wrong_resumes,
        1
    );
}

#[test]
fn suspected_and_confirmed_tracking_positions_match_guard_off() {
    let mut on = Session::new(trained(guarding()));
    let mut off = Session::new(trained(Params::default()));
    let before = torso_loss();
    on.run(0.5, &before);
    off.run(0.5, &before);
    let moved = raised_torso(0.27);
    for _ in 0..160 {
        let a = on.step(&moved);
        let b = off.step(&moved);
        for (a, b) in a.iter().flatten().zip(b.iter().flatten()) {
            assert_eq!(output_bits(a), output_bits(b));
        }
    }
    let log = on.engine.take_resume_log_updates();
    assert_eq!(log.len(), 2, "{log:?}");
    assert_eq!(log[1].side, super::super::ResumeSide::Misplaced);
}

#[test]
fn fit_watch_does_not_sample_a_suspect_or_confirmed_torso() {
    let params = Params {
        fit_watch: 1.0,
        fit_gap_s: 1.0,
        ..guarding()
    };
    let mut session = Session::new(trained(params));
    session.run(20.0, &Scene::default());
    let before = session.engine.fit.baseline(Part::Torso).unwrap().clone();
    let status = session.engine.fit_status(Part::Torso);
    let learned_before = learned(&session.engine, TORSO);
    session.run(0.5, &torso_loss());
    session.run(5.0, &raised_torso(0.27));
    assert!(session.engine.misplaced(TORSO));
    assert_eq!(session.engine.fit.baseline(Part::Torso), Some(&before));
    session.run(20.0, &raised_torso(0.27));
    assert!(session.engine.misplaced(TORSO));
    assert_eq!(session.engine.fit.baseline(Part::Torso), Some(&before));
    assert_eq!(session.engine.fit_status(Part::Torso), status);
    assert_eq!(learned(&session.engine, TORSO), learned_before);
}

// The leverage of `motion eval --dense`

/// It has to describe the combination which an estimate would use.
#[test]
fn the_leverage_reads_no_reference_which_the_rules_leave_out() {
    let leverage = |session: &Session, scene: &Scene, hidden: &[u32]| {
        let body = session.body(scene);
        let sample = body.samples[RIGHT as usize - 1];
        let learned = session.engine.ridge_learned(RIGHT).unwrap();
        let refs = body.references_for(RIGHT, hidden);
        let value = session.engine.ridge_leverage(&learned, &sample, &refs);
        value.unwrap().to_bits()
    };
    for (rule, scene, left_out) in [
        (guarding(), ankle(-0.4), LEFT),
        (watching_torso(), far(1.0), TORSO),
    ] {
        for (params, used) in [(rule, false), (Params::default(), true)] {
            let session = returned(params, 6.0, &lost(0.0), &scene);
            let all = leverage(&session, &scene, &[]);
            let without = leverage(&session, &scene, &[left_out]);
            assert_eq!(all != without, used, "{left_out}");
        }
    }
}
