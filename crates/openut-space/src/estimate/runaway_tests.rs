//! LE-28 synthetic runaways of a standing body's left ankle: stops which last
//! through losses, return without a model, and end near the body.

use std::sync::OnceLock;

use super::ridge::leg_body as leg;
use super::*;

const START: u64 = 660_000_000;
const STEP: u64 = 10_000;
const TARGET: u32 = leg::LEFT_ANKLE;
const EPS: f64 = 1e-9;

/// Ten minutes of the shared body, enough for every model.
fn trained() -> Estimator {
    static BASE: OnceLock<Estimator> = OnceLock::new();
    BASE.get_or_init(|| {
        let mut engine = untrained();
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

/// The first seconds of a session, before any model can be used.
fn untrained() -> Estimator {
    let mut engine = Estimator::default();
    engine.set_method(Method::Ridge);
    engine.set_gate(Gate::Turn);
    engine.set_report_tracked(true);
    engine.set_runaway(true);
    engine.set_calibrated(true, 0);
    engine.observe_floor(0.0);
    engine
}

#[derive(Clone)]
struct Row {
    at: u64,
    raw: Vec3,
    hmd: Vec3,
    out: EstimateOutput,
}
impl Row {
    fn distance(&self) -> f64 {
        (self.out.position - self.hmd).norm()
    }
    fn raw_distance(&self) -> f64 {
        (self.raw - self.hmd).norm()
    }
    fn has(&self, kind: EventKind, reason: Reason) -> bool {
        self.out
            .events
            .iter()
            .any(|e| e.kind == kind && e.reason == Some(reason))
    }
    fn entered(&self) -> bool {
        self.out
            .events
            .iter()
            .any(|e| e.kind == EventKind::Runaway && e.reason != Some(Reason::Continued))
    }
    fn recovered(&self) -> bool {
        self.out.events.iter().any(|e| e.kind == EventKind::Recover)
    }
}

/// One tracker pose of the frozen standing body, with everything adjustable.
#[derive(Clone)]
struct Input {
    status: i8,
    ankle: Vec3,
    turn: Quat,
    head: Vec3,
    others: Vec3,
    hmd: bool,
}
impl Default for Input {
    fn default() -> Self {
        Self {
            status: 2,
            ankle: Vec3::ZERO,
            turn: Quat::IDENTITY,
            head: Vec3::ZERO,
            others: Vec3::ZERO,
            hmd: true,
        }
    }
}
fn ankle(x: f64) -> Input {
    Input {
        ankle: Vec3::new(x, 0.0, 0.0),
        ..Input::default()
    }
}
fn lost(x: f64) -> Input {
    Input {
        status: 4,
        ..ankle(x)
    }
}

struct Session {
    engine: Estimator,
    at: u64,
    rows: Vec<Row>,
    /// Keep only these references, to control which models are usable.
    only: Option<Vec<ReferenceId>>,
}
impl Session {
    /// Six seconds of ordinary tracking precede every scenario.
    fn new(engine: Estimator) -> Self {
        let mut session = Self {
            engine,
            at: START - 6_000_000,
            rows: Vec::new(),
            only: None,
        };
        session.run(6.0, |_| Input::default());
        assert!(session.rows.iter().all(|r| r.out.phase == Phase::Tracking));
        session.rows.clear();
        session
    }
    fn sample(&self, input: &Input) -> (TrackerSample, Vec<Reference>) {
        let mut scene = leg::body(START);
        for sample in &mut scene.samples {
            sample.at_us = self.at;
        }
        for reference in &mut scene.references {
            reference.at_us = self.at;
            reference.position = reference.position
                + if reference.id == ReferenceId::Hmd {
                    input.head
                } else {
                    input.others
                };
        }
        let mut sample = scene.samples[1];
        sample.position = sample.position + input.ankle;
        sample.rotation = sample.rotation * input.turn;
        sample.status = input.status;
        sample.state = u8::from(input.status != 2);
        let mut references = scene.references_for(TARGET, &[]);
        references.retain(|r| {
            (input.hmd || r.id != ReferenceId::Hmd)
                && self.only.as_ref().is_none_or(|ids| ids.contains(&r.id))
        });
        (sample, references)
    }
    fn step(&mut self, input: Input) -> &Row {
        self.at += STEP;
        let (sample, references) = self.sample(&input);
        let hmd = leg::body(START).references[0].position + input.head;
        let out = self.engine.step(sample, &references);
        assert!(finite(out.position));
        if let Some(last) = self.rows.last()
            && self.engine.runaway_active(TARGET)
        {
            let moved = (out.position - last.out.position).norm();
            assert!(moved <= 4.0 * 0.01 + EPS, "{moved} m in one pose");
            assert_eq!(out.velocity, Vec3::ZERO);
        }
        self.rows.push(Row {
            at: self.at,
            raw: sample.position,
            hmd,
            out,
        });
        self.rows.last().unwrap()
    }
    fn run(&mut self, duration_s: f64, input: impl Fn(f64) -> Input) -> &mut Self {
        for tick in 1..=(duration_s * 100.0).round() as u64 {
            self.step(input(tick as f64 * 0.01));
        }
        self
    }
    fn tracker(&self) -> &Tracker {
        &self.engine.trackers[&TARGET]
    }
    fn active(&self) -> bool {
        self.engine.runaway_active(TARGET)
    }
    /// The index of the only entry so far.
    fn entry(&self) -> usize {
        let entries: Vec<_> = (0..self.rows.len())
            .filter(|&i| self.rows[i].entered())
            .collect();
        assert_eq!(entries.len(), 1, "{entries:?}");
        entries[0]
    }
    fn max_distance(&self) -> f64 {
        self.rows.iter().map(Row::distance).fold(0.0, f64::max)
    }
    fn count(&self, kind: EventKind, reason: Reason) -> usize {
        self.rows.iter().filter(|r| r.has(kind, reason)).count()
    }
}

/// The accelerated horizontal departure shared with the LE-21 fixture.
fn accelerated(t: f64) -> f64 {
    if t <= 2.0 {
        0.65 * t * t
    } else {
        2.6 + 1.6 * (t - 2.0)
    }
}
fn body_ankle() -> Vec3 {
    leg::body(START).samples[1].position
}
fn engines() -> [(&'static str, Estimator); 2] {
    [("trained", trained()), ("untrained", untrained())]
}

/// Scenario (a): 37 seconds away with a short loss every four seconds.
fn interrupted_departure(t: f64) -> Input {
    if t > 37.5 {
        ankle(0.0)
    } else if t > 37.0 || (t >= 2.5 && (t - 2.5) % 4.0 < 0.3) {
        lost(accelerated(t))
    } else {
        ankle(accelerated(t))
    }
}

#[test]
fn short_losses_continue_one_stop_until_the_tracker_is_back_at_the_body() {
    for (name, engine) in engines() {
        for gate in [Gate::Turn, Gate::Score] {
            let mut session = Session::new(engine.clone());
            session.engine.set_gate(gate);
            session.run(40.0, interrupted_departure);
            let context = format!("{name}/{gate:?}");
            assert!(session.max_distance() <= 2.5 + EPS, "{context}");
            let entry = session.entry();
            assert!(session.rows[entry].has(EventKind::Runaway, Reason::Far));
            // Every return from a loss is an event of the same stop.
            let status = |index: usize| interrupted_departure((index + 1) as f64 * 0.01).status;
            let returns: Vec<_> = (1..session.rows.len())
                .filter(|&index| status(index - 1) == 4 && status(index) == 2)
                .collect();
            assert_eq!(returns.len(), 10, "{context}");
            for &index in &returns {
                assert!(session.rows[index].has(EventKind::Runaway, Reason::Continued));
            }
            assert_eq!(session.count(EventKind::Runaway, Reason::Continued), 10);
            assert_eq!(session.engine.statistics().runaway_losses, 10);
            let recoveries: Vec<_> = session.rows.iter().filter(|r| r.recovered()).collect();
            assert_eq!(recoveries.len(), 1, "{context}");
            let recovered = recoveries[0];
            let back = session.rows[*returns.last().unwrap()].at;
            assert!(
                recovered.at >= back && recovered.at - back <= 1_100_000,
                "{context}"
            );
            let reason = recovered
                .out
                .events
                .iter()
                .find(|e| e.kind == EventKind::Recover)
                .unwrap()
                .reason;
            if name == "trained" {
                assert!(matches!(reason, Some(Reason::Agreed | Reason::Near)));
            } else {
                assert_eq!(reason, Some(Reason::Near));
            }
            assert!(!session.active());
            assert_eq!(session.rows.last().unwrap().out.phase, Phase::Tracking);
        }
    }
}

#[test]
fn a_loss_which_ends_far_away_enters_a_stop_on_its_first_tracked_pose() {
    for (name, engine) in engines() {
        // Scenario (b): the ankle stays 5 m away for ten seconds.
        let mut session = Session::new(engine.clone());
        session.run(1.0, |_| lost(0.0));
        assert_eq!(session.rows.last().unwrap().out.phase, Phase::Holding);
        session.step(ankle(5.0));
        let first = session.rows.last().unwrap().clone();
        assert!(first.has(EventKind::Runaway, Reason::Return), "{name}");
        assert!(!first.recovered());
        assert_eq!(
            first.out.phase,
            if name == "trained" {
                // The held loss (`still`) starts estimating without a turn.
                Phase::Runaway
            } else {
                Phase::Holding
            }
        );
        session.run(9.99, |_| ankle(5.0));
        assert!(session.active());
        session.run(0.5, |_| lost(5.0));
        session.run(3.0, |_| ankle(0.0));
        assert!(session.max_distance() <= 2.0 + EPS, "{name}");
        session.entry();
        assert_eq!(session.rows.iter().filter(|r| r.recovered()).count(), 1);
        assert_eq!(session.rows.last().unwrap().out.phase, Phase::Tracking);

        // State 3 discards the models but not the place next to the body.
        let mut session = Session::new(engine.clone());
        session.run(0.2, |_| Input {
            status: 3,
            ..ankle(0.0)
        });
        let first = session.step(ankle(5.0)).clone();
        assert!(first.has(EventKind::Runaway, Reason::Return), "{name}");
        assert_eq!(first.out.phase, Phase::Holding);
        assert_eq!(first.out.state, 0);
        session.run(5.0, |_| ankle(5.0));
        assert!(session.max_distance() <= 2.0 + EPS, "{name}");

        // A loss which began while blending is judged in the same way.
        let mut session = Session::new(engine);
        session.run(0.5, |_| lost(0.0));
        session.run(0.05, |_| ankle(0.3));
        assert_eq!(session.rows.last().unwrap().out.phase, Phase::Blending);
        session.run(0.5, |_| lost(0.3));
        assert!(
            session
                .step(ankle(5.0))
                .has(EventKind::Runaway, Reason::Return),
            "{name}"
        );
    }
}

#[test]
fn an_estimated_loss_keeps_its_model_and_offset_when_it_ends_far_away() {
    for method in [Method::Ridge, Method::Joint] {
        let mut session = Session::new(trained());
        session.engine.set_method(method);
        // Bending the shin by more than the threshold starts the estimate.
        let turned = |status, x, angle| Input {
            status,
            turn: leg::rx(angle),
            ..ankle(x)
        };
        session.run(1.0, |t| turned(4, 0.0, -0.3 * t));
        assert_eq!(session.rows.last().unwrap().out.phase, Phase::Estimating);
        let connection = |session: &Session| {
            let t = session.tracker();
            (
                t.ridge_active
                    .as_ref()
                    .map(|a| (a.model.mask, a.offset, a.at_us)),
                t.active.as_ref().map(|a| (a.reference, a.offset, a.at_us)),
            )
        };
        let before = connection(&session);
        assert_eq!(before.0.is_some(), method == Method::Ridge);
        assert!(before.0.is_some() || before.1.is_some());
        let first = session.step(turned(2, 5.0, -0.3)).clone();
        let entry = first
            .out
            .events
            .iter()
            .find(|e| e.kind == EventKind::Runaway)
            .unwrap();
        assert_eq!(entry.reason, Some(Reason::Return));
        assert!(entry.reference.is_some() && entry.score_mm.is_some());
        assert_eq!(first.out.events.len(), 1, "{:?}", first.out.events);
        assert_eq!(first.out.phase, Phase::Runaway);
        assert_eq!(connection(&session), before, "{method:?}");
        session.run(1.0, |_| turned(2, 5.0, -0.3));
        assert_eq!(connection(&session), before, "{method:?}");
        assert!(session.max_distance() <= 2.0 + EPS);
    }
}

#[test]
fn a_departure_during_the_recovery_blend_stops_at_the_reach_of_the_body() {
    for (name, engine) in engines() {
        let mut session = Session::new(engine);
        session.run(1.0, |_| lost(0.0));
        // Find the place 2.4 m from the HMD, then leave it at 1.5 m/s.
        let hmd = leg::body(START).references[0].position;
        let start = (0..500)
            .map(|i| f64::from(i) * 0.01)
            .find(|x| (body_ankle() + Vec3::new(*x, 0.0, 0.0) - hmd).norm() >= 2.4)
            .unwrap();
        session.run(1.0, |t| ankle(start + 1.5 * (t - 0.01)));
        let entry = session.entry();
        assert!(session.rows[entry].has(EventKind::Runaway, Reason::Far));
        assert_eq!(session.rows[entry - 1].out.phase, Phase::Blending, "{name}");
        assert!(session.rows[entry].raw_distance() > 2.5);
        assert!(session.rows[entry - 1].raw_distance() <= 2.5);
        assert!(session.active());
        assert!(session.max_distance() <= 2.5 + EPS, "{name}");
    }
}

#[test]
fn slow_departures_stop_on_the_first_pose_beyond_the_reach_of_the_body() {
    for (name, engine) in engines() {
        // Scenario (c): slower than the two-second window can notice.
        let mut session = Session::new(engine.clone());
        session.run(20.0, |t| ankle(0.2 * t));
        let entry = session.entry();
        assert!(session.rows[entry].has(EventKind::Runaway, Reason::Far));
        assert!(session.rows[entry].raw_distance() > 2.5);
        assert!(session.rows[entry - 1].raw_distance() <= 2.5);
        assert!(session.max_distance() <= 2.5 + EPS, "{name}");

        // Without the last near position only the window is left.
        let mut session = Session::new(engine);
        session.engine.params.runaway_return = 0.0;
        session.run(20.0, |t| ankle(0.2 * t));
        assert!(!session.rows.iter().any(Row::entered), "{name}");
    }
}

#[test]
fn a_tracker_left_behind_by_the_hmd_does_not_enter_a_stop() {
    for (name, engine) in engines() {
        for (displacement, expected) in [(0.0, false), (0.4, false), (0.6, true)] {
            // Scenario (d): the user walks 4 m away from a resting tracker.
            let mut enabled = Session::new(engine.clone());
            let mut disabled = Session::new(engine.clone());
            disabled.engine.set_runaway(false);
            for session in [&mut enabled, &mut disabled] {
                let away = |status, x, meters: f64| Input {
                    status,
                    head: Vec3::new(0.0, 0.0, meters),
                    others: Vec3::new(0.0, 0.0, meters),
                    ..ankle(x)
                };
                session.run(4.0, |t| away(2, 0.0, t));
                session.run(2.0, |_| away(4, 0.0, 4.0));
                session.run(3.0, |_| away(2, displacement, 4.0));
            }
            assert_eq!(
                enabled.rows.iter().any(Row::entered),
                expected,
                "{name}/{displacement}"
            );
            if !expected {
                for (a, b) in enabled.rows.iter().zip(&disabled.rows) {
                    assert_eq!(a.out, b.out, "{name}/{displacement}");
                }
            }
        }
        // Only the HMD's own position jumps, before and after a loss.
        let mut session = Session::new(engine);
        let jumped = |status, meters| Input {
            status,
            head: Vec3::new(meters, 0.0, 0.0),
            ..ankle(0.0)
        };
        session.run(1.0, |_| jumped(2, 3.0));
        session.run(0.5, |_| jumped(4, 3.0));
        session.run(1.0, |_| jumped(2, 3.0));
        assert!(!session.rows.iter().any(Row::entered), "{name}");
    }
}

#[test]
fn the_last_near_position_follows_tracking_only_and_is_dropped_with_the_space() {
    let mut session = Session::new(trained());
    let near = |session: &Session| session.tracker().near_position;
    session.run(0.5, |_| ankle(0.2));
    let expected = Some(body_ankle() + Vec3::new(0.2, 0.0, 0.0));
    assert_eq!(near(&session), expected);
    // Beyond 2.0 m of the HMD the previous place is kept.
    session.run(0.3, |_| ankle(1.6));
    assert!(session.rows.last().unwrap().raw_distance() > 2.0);
    assert_eq!(session.rows.last().unwrap().out.phase, Phase::Tracking);
    assert_eq!(near(&session), expected);
    // A loss, the blend after it, state 3 and a stop keep it as well.
    session.run(0.3, |_| lost(1.0));
    assert_eq!(near(&session), expected);
    session.run(0.05, |_| ankle(1.0));
    assert_eq!(session.rows.last().unwrap().out.phase, Phase::Blending);
    assert_eq!(near(&session), expected);
    session.run(0.1, |_| Input {
        status: 3,
        ..ankle(1.0)
    });
    assert_eq!(near(&session), expected);
    session.run(1.0, |_| ankle(5.0));
    assert!(session.active());
    session.run(0.2, |_| lost(1.0));
    session.run(0.5, |_| ankle(0.1));
    assert!(session.active());
    assert_eq!(near(&session), expected);
    // Tracking resumes, and the place is updated again.
    session.run(3.0, |_| ankle(0.1));
    assert_eq!(
        near(&session),
        Some(body_ankle() + Vec3::new(0.1, 0.0, 0.0))
    );
    let at = session.at;
    for discard in [
        |e: &mut Estimator, at| e.set_calibrated(false, at),
        |e: &mut Estimator, at| e.reset_all(Reason::Calibration, at),
        |e: &mut Estimator, at| e.reset_all(Reason::SpaceChange, at),
        |e: &mut Estimator, at| e.reset_tracker(TARGET, Reason::Reconnect, at),
        |e: &mut Estimator, at| e.disconnect_tracker(TARGET, at),
    ] {
        let mut engine = session.engine.clone();
        assert!(!engine.trackers[&TARGET].sent.is_empty());
        discard(&mut engine, at);
        assert_eq!(engine.trackers[&TARGET].near_position, None);
        assert!(engine.trackers[&TARGET].sent.is_empty());
    }
}

#[test]
fn a_stop_without_a_model_returns_to_the_position_sent_before_the_departure() {
    for tracked in [true, false] {
        let mut session = Session::new(untrained());
        session.engine.set_report_tracked(tracked);
        session.run(6.0, |t| ankle(accelerated(t)));
        let entry = session.entry();
        let detected = session.rows[entry].at;
        assert!(session.rows[entry].has(EventKind::Runaway, Reason::Far));
        assert!(
            session.rows[entry]
                .out
                .events
                .iter()
                .any(|e| e.kind == EventKind::Hold)
        );
        // Four seconds before the entry the ankle was still at the body.
        let back = body_ankle();
        let offset = (session.rows[entry - 1].out.position - back).norm();
        assert!(offset > 1.5);
        let since = |row: &Row| (row.at - detected) as f64 / 1e6;
        for row in &session.rows[entry..] {
            assert_eq!(row.out.phase, Phase::Holding);
            assert_eq!(row.out.state, u8::from(!tracked));
            assert!(since(row) < 0.2 || row.distance() <= 2.0 + EPS);
            // params.fix_speed_m_s is 1 m/s.
            assert!(since(row) < offset + 0.1 || (row.out.position - back).norm() <= 0.05);
        }

        // The same place is held through a loss, after which it still counts.
        session.run(1.0, |_| lost(8.0));
        let held = session.rows.last().unwrap();
        assert_eq!(held.out.position, back);
        assert_eq!(held.out.state, u8::from(!tracked));
        assert_eq!(held.out.phase, Phase::Holding);
        // The loss of a holding stop is counted, although it has no event.
        assert_eq!(session.engine.statistics().runaway_losses, 1);
        assert_eq!(session.count(EventKind::Start, Reason::Runaway), 0);
        assert!(
            session
                .step(ankle(9.0))
                .has(EventKind::Runaway, Reason::Continued)
        );

        // It holds without the HMD, and follows it once the body walks away.
        session.run(1.0, |_| Input {
            hmd: false,
            ..ankle(9.0)
        });
        assert_eq!(session.rows.last().unwrap().out.position, back);
        let from = session.rows.len();
        session.run(4.0, |t| Input {
            head: Vec3::new(0.0, 0.0, t),
            others: Vec3::new(0.0, 0.0, t),
            ..ankle(-9.0)
        });
        assert!(session.active());
        assert!(
            session.rows[from..]
                .iter()
                .all(|r| r.distance() <= 2.0 + EPS)
        );
        assert!((session.rows.last().unwrap().distance() - 2.0).abs() <= EPS);
    }
}

#[test]
fn the_return_position_is_the_one_sent_during_a_loss_which_ended_shortly_before() {
    let mut session = Session::new(untrained());
    session.run(0.5, |t| ankle(0.6 * t));
    session.run(4.0, |_| lost(0.3));
    let held = session.rows.last().unwrap().out.position;
    assert_eq!(held, body_ankle() + Vec3::new(0.3, 0.0, 0.0));
    // The camera finds the ankle back at the body, and loses it a second later.
    session.run(4.0, |t| ankle(1.9 * t * t));
    let entry = session.entry();
    let elapsed = (session.rows[entry].at - session.rows[449].at) as f64 / 1e6;
    assert!((0.9..=1.2).contains(&elapsed), "{elapsed}");
    assert!((session.rows.last().unwrap().out.position - held).norm() <= 1e-9);
}

#[test]
fn the_length_of_the_return_is_adjustable_and_zero_holds_the_entry_position() {
    for back_s in [0.0, 1.0, 4.0] {
        let mut session = Session::new(untrained());
        session.engine.params.runaway_back_s = back_s;
        session.run(6.0, |t| ankle(accelerated(t)));
        let entry = session.entry();
        let last = session.rows.last().unwrap();
        if back_s == 0.0 {
            assert_eq!(last.out.position, session.rows[entry - 1].out.position);
            assert_eq!(last.out.state, 1);
        } else {
            // The first pose of every 0.1 s is kept, so the oldest one is at
            // most that much newer. The ankle rested before the scenario.
            let wanted = session.rows[entry].at - (back_s * 1e6) as u64;
            let sent = session
                .rows
                .iter()
                .find(|r| r.at >= wanted && r.at % 100_000 == 0)
                .filter(|_| wanted >= START)
                .map_or(body_ankle(), |r| r.out.position);
            assert_eq!(wanted >= START, back_s == 1.0);
            assert!((last.out.position - sent).norm() <= 1e-9, "{back_s}");
            assert_eq!(last.out.state, 0);
        }
    }
}

#[test]
fn a_stop_resumes_with_a_model_and_holds_in_place_when_the_model_is_lost_midway() {
    let waist = ReferenceId::Tracker(leg::WAIST);
    let mut session = Session::new(trained());
    session.engine.set_method(Method::Joint);
    // Only the waist still has a learned pair, and it is not available yet.
    session
        .engine
        .trackers
        .get_mut(&TARGET)
        .unwrap()
        .pairs
        .retain(|id, _| *id == waist);
    session.only = Some(vec![ReferenceId::Hmd]);
    session.run(3.0, |t| ankle(accelerated(t)));
    session.entry();
    assert_eq!(session.rows.last().unwrap().out.phase, Phase::Holding);
    session.only = Some(vec![ReferenceId::Hmd, waist]);
    let held = session.rows.last().unwrap().out.position;
    let resumed = session.step(ankle(6.0)).clone();
    assert!(
        resumed
            .out
            .events
            .iter()
            .any(|e| e.kind == EventKind::Resume)
    );
    assert_eq!(resumed.out.phase, Phase::Runaway);
    assert_eq!(resumed.out.position, held);
    session.run(0.5, |_| ankle(6.0));
    // The model disappears: its last position is already next to the body.
    let last = session.rows.last().unwrap().out.position;
    session.only = Some(vec![ReferenceId::Hmd]);
    session.run(1.0, |_| ankle(6.0));
    let row = session.rows.last().unwrap();
    assert_eq!(row.out.phase, Phase::Holding);
    assert_eq!(row.out.state, 0);
    assert_eq!(row.out.position, last);
    assert!(session.active());
}

#[test]
fn a_stop_ends_near_the_body_only_without_a_model_or_after_a_loss() {
    // No model: one second within 2.0 m, and not a moment less.
    for (stay, expected) in [(1.2, true), (0.9, false)] {
        let mut session = Session::new(untrained());
        session.run(4.0, |t| ankle(accelerated(t)));
        session.run(stay, |_| ankle(0.5));
        session.run(1.0, |_| ankle(3.0));
        assert_eq!(
            session.count(EventKind::Recover, Reason::Near),
            usize::from(expected)
        );
        // Leaving again after the recovery is a new stop.
        assert!(session.active());
        assert_eq!(
            session.rows.iter().filter(|r| r.entered()).count(),
            1 + usize::from(expected)
        );
    }
    // 2.0 m is closer than the 2.5 m which enters.
    let mut session = Session::new(untrained());
    session.run(4.0, |t| ankle(accelerated(t)));
    session.run(5.0, |_| ankle(1.6));
    assert!((2.0..2.5).contains(&session.rows.last().unwrap().raw_distance()));
    assert!(session.active());
    // Without the HMD nothing says that the tracker is near.
    session.run(3.0, |_| Input {
        hmd: false,
        ..ankle(0.0)
    });
    assert!(session.active());

    // A model without a loss is asked for ten seconds, and is kept.
    let mut session = Session::new(trained());
    session.run(4.0, |t| ankle(accelerated(t)));
    let samples = session.engine.ridge_status(TARGET).unwrap();
    session.run(5.0, |_| ankle(1.0));
    assert!(session.rows.last().unwrap().raw_distance() < 2.0);
    assert!(session.active());
    session.run(5.1, |_| ankle(1.0));
    let recovered = session.rows.iter().find(|r| r.recovered()).unwrap();
    assert!(recovered.has(EventKind::Recover, Reason::Timeout));
    // The last pose beyond 2.5 m was at four seconds.
    assert_eq!(recovered.at - START, 14_000_000);
    assert_eq!(session.count(EventKind::Reset, Reason::Outlier), 0);
    assert_eq!(session.engine.ridge_status(TARGET).unwrap(), samples);

    // After a loss the camera is trusted within one second.
    let mut session = Session::new(trained());
    session.run(4.0, |t| ankle(accelerated(t)));
    session.run(0.3, |_| lost(5.0));
    session.run(1.1, |_| ankle(1.0));
    let recovered = session.rows.iter().find(|r| r.recovered()).unwrap();
    assert!(recovered.has(EventKind::Recover, Reason::Near));
    assert_eq!(recovered.at - START, 5_310_000);
}

#[test]
fn the_timeout_counts_from_the_last_far_pose_and_the_return_from_a_loss() {
    for (place, reason, delay) in [
        (0.0, Reason::Agreed, 1_000_000),
        // Within 2.5 m, but neither near nor where the model expects it.
        (1.6, Reason::Timeout, 9_990_000),
    ] {
        let mut session = Session::new(trained());
        session.run(4.0, |t| ankle(accelerated(t)));
        session.run(20.0, |_| ankle(5.0));
        let first = session.at + STEP;
        session.run(12.0, |_| ankle(place));
        assert!(session.rows[2400].raw_distance() <= 2.5);
        let recovered = session.rows.iter().find(|r| r.recovered()).unwrap();
        assert!(recovered.has(EventKind::Recover, reason), "{place}");
        assert_eq!(recovered.at - first, delay, "{place}");
    }
    // The untrained stop comes back by distance.
    let mut session = Session::new(untrained());
    session.run(4.0, |t| ankle(accelerated(t)));
    session.run(20.0, |_| ankle(5.0));
    let first = session.at + STEP;
    session.run(2.0, |_| ankle(0.0));
    let recovered = session.rows.iter().find(|r| r.recovered()).unwrap();
    assert!(recovered.has(EventKind::Recover, Reason::Near));
    assert_eq!(recovered.at - first, 1_000_000);

    // A loss restarts the ten seconds.
    let mut session = Session::new(trained());
    session.run(4.0, |t| ankle(accelerated(t)));
    session.run(9.0, |_| ankle(1.6));
    session.run(0.1, |_| lost(1.6));
    let first = session.at + STEP;
    session.run(11.0, |_| ankle(1.6));
    let recovered = session.rows.iter().find(|r| r.recovered()).unwrap();
    assert!(recovered.has(EventKind::Recover, Reason::Timeout));
    assert_eq!(recovered.at - first, 10_000_000);
}

#[test]
fn only_a_timeout_of_the_residual_rule_discards_the_model() {
    let mut session = Session::new(trained());
    session.engine.params.runaway_rule = 3.0;
    // Lifted by 0.8 m the ankle stays within reach, away from the model.
    let lifted = |t: f64| Input {
        ankle: Vec3::new(0.0, (t / 0.6).min(1.0) * 0.8, 0.0),
        ..Input::default()
    };
    session.run(12.0, lifted);
    let entry = session.entry();
    assert!(session.rows[entry].has(EventKind::Runaway, Reason::Residual));
    let recovered = session.rows.iter().find(|r| r.recovered()).unwrap();
    assert!(recovered.has(EventKind::Recover, Reason::Timeout));
    assert!(recovered.has(EventKind::Reset, Reason::Outlier));
    assert_eq!(recovered.at - session.rows[entry].at, 10_000_000);
}

#[test]
fn the_residual_rule_requires_the_tracker_itself_to_move() {
    // The references carry the model 0.8 m away from a resting tracker.
    let carried = |t: f64| Input {
        head: Vec3::new(-0.4 * t.min(2.0), 0.0, 0.0),
        others: Vec3::new(-0.4 * t.min(2.0), 0.0, 0.0),
        ..Input::default()
    };
    let lifted = |t: f64| Input {
        ankle: Vec3::new(0.0, (t / 0.6).min(1.0) * 0.8, 0.0),
        ..Input::default()
    };
    for method in [Method::Ridge, Method::Joint] {
        for (rule, move_m, expected_carried, expected_lifted) in [
            (3.0, 0.5, false, true),
            (3.0, 0.0, true, true),
            (1.0, 0.5, false, false),
            (1.0, 0.0, false, false),
        ] {
            for (input, expected) in [
                (&carried as &dyn Fn(f64) -> Input, expected_carried),
                (&lifted, expected_lifted),
            ] {
                let mut session = Session::new(trained());
                session.engine.set_method(method);
                session.engine.params.runaway_rule = rule;
                session.engine.params.runaway_resid_move_m = move_m;
                session.run(3.0, input);
                assert_eq!(
                    session
                        .rows
                        .iter()
                        .any(|r| r.has(EventKind::Runaway, Reason::Residual)),
                    expected,
                    "{method:?}/rule={rule}/move={move_m}"
                );
            }
        }
    }
}

#[test]
fn resets_and_state_three_end_a_stop_with_its_return_position() {
    for (name, engine) in engines() {
        let mut session = Session::new(engine);
        session.run(3.0, |t| ankle(accelerated(t)));
        assert!(session.active());
        let at = session.at;
        for end in [
            |e: &mut Estimator, at| e.reset_all(Reason::Calibration, at),
            |e: &mut Estimator, at| e.reset_all(Reason::SpaceChange, at),
            |e: &mut Estimator, at| e.disconnect_tracker(TARGET, at),
        ] {
            let mut engine = session.engine.clone();
            end(&mut engine, at);
            assert!(!engine.runaway_active(TARGET), "{name}");
            assert!(engine.trackers[&TARGET].stop.is_none());
        }
        session.step(Input {
            status: 3,
            ..ankle(5.0)
        });
        assert!(!session.active(), "{name}");
        // It is still far away: the first tracked pose stops it again.
        let row = session.step(ankle(5.0)).clone();
        assert!(row.has(EventKind::Runaway, Reason::Return), "{name}");
    }
}

/// A name, a length in seconds, and the input at each of its times.
type Scenario = (&'static str, f64, fn(f64) -> Input);

/// Every scenario of the design's synthetic runaways, and ordinary tracking.
fn scenarios() -> Vec<Scenario> {
    vec![
        ("ordinary", 8.0, |t| Input {
            status: if (3.0..5.0).contains(&t) { 4 } else { 2 },
            turn: leg::rx(0.2 * t),
            ..ankle(0.05 * t)
        }),
        ("accelerated", 12.0, |t| {
            ankle(if t < 6.0 { accelerated(t) } else { 0.0 })
        }),
        ("lifted", 6.0, |t| Input {
            ankle: Vec3::new(0.0, (t / 0.6).min(1.0) * 0.8, 0.0),
            ..Input::default()
        }),
        ("interrupted", 40.0, interrupted_departure),
        ("far return", 15.0, |t| {
            if t < 1.0 || (11.0..11.5).contains(&t) {
                lost(if t < 1.0 { 0.0 } else { 5.0 })
            } else {
                ankle(if t < 11.0 { 5.0 } else { 0.0 })
            }
        }),
        ("slow", 20.0, |t| ankle(0.2 * t)),
        ("left behind", 9.0, |t| Input {
            status: if (4.0..6.0).contains(&t) { 4 } else { 2 },
            head: Vec3::new(0.0, 0.0, t.min(4.0)),
            ..ankle(0.0)
        }),
        ("state three", 6.0, |t| Input {
            status: if (1.0..1.2).contains(&t) { 3 } else { 2 },
            ..ankle(if t < 1.2 { 0.0 } else { 5.0 })
        }),
    ]
}

/// With the option off, none of the LE-28 values may reach the output.
#[test]
fn the_new_values_are_inert_while_the_runaway_stop_is_off() {
    for (engine_name, engine) in engines() {
        for (name, duration_s, input) in scenarios() {
            let mut engine = engine.clone();
            engine.set_runaway(false);
            for tracker in engine.trackers.values_mut() {
                tracker.sent.clear();
            }
            let mut defaults = Session::new(engine.clone());
            engine.params = Params {
                runaway_rule: 3.0,
                runaway_return: 0.0,
                runaway_back_s: 0.0,
                runaway_resid_move_m: 0.0,
                ..Params::default()
            };
            let mut before = Session::new(engine);
            for tick in 1..=(duration_s * 100.0) as u64 {
                let input = input(tick as f64 * 0.01);
                defaults.step(input.clone());
                before.step(input);
                let (a, b) = (defaults.rows.last().unwrap(), before.rows.last().unwrap());
                let context = format!("{engine_name}/{name}/{tick}");
                assert_eq!(a.out, b.out, "{context}");
                vector_bits(a.out.position, b.out.position);
                assert!(!a.entered() && !defaults.active(), "{context}");
            }
            for (a, b) in defaults
                .engine
                .trackers
                .values()
                .zip(before.engine.trackers.values())
            {
                assert_eq!(a.last_position, b.last_position);
                assert!(a.sent.is_empty());
            }
        }
    }
}

fn vector_bits(a: Vec3, b: Vec3) {
    assert_eq!(
        [a.x, a.y, a.z].map(f64::to_bits),
        [b.x, b.y, b.z].map(f64::to_bits)
    );
}
