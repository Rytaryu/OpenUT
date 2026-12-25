//! SB-1: a state 3 which OpenUT caused by making a client the host keeps the
//! learning. The analytic three-tracker body and the production defaults.

use std::collections::BTreeMap;

use openut_space::estimate::{
    EstimateOutput, Estimator, Event, EventKind, Gate, Method, Params, Phase, Reason, Reference,
    ReferenceId, RoleRestart, TrackerSample,
};
use openut_space::{Quat, Vec3};

#[path = "common/loss_ridge_body.rs"]
mod leg;

const S: u64 = 1_000_000;
/// The host changes here: 100 seconds of learning, more than the 90 required.
const CHANGE: u64 = 100 * S;
const HOST: u32 = leg::LEFT_ANKLE;
const OTHERS: [u32; 2] = [leg::WAIST, leg::RIGHT_ANKLE];

/// Feeds the estimator like the runtime: a tracker is a reference only with the
/// pose which the estimator passed on as tracked.
#[derive(Clone)]
struct Session {
    estimator: Estimator,
    trackers: BTreeMap<u32, Reference>,
    /// Freezes the whole body, so that only the statuses and turns change.
    frozen: Option<u64>,
    /// Where the host actually is, relative to the analytic body.
    offset: Vec3,
}

impl Session {
    fn new(params: Params, gate: Gate) -> Self {
        let mut estimator = Estimator::new(params).unwrap();
        estimator.set_method(Method::Ridge);
        estimator.set_gate(gate);
        estimator.set_calibrated(true, 0);
        Self {
            estimator,
            trackers: BTreeMap::new(),
            frozen: None,
            offset: Vec3::ZERO,
        }
    }

    fn trained(params: Params, gate: Gate) -> Self {
        let mut session = Self::new(params, gate);
        for tick in 0..CHANGE / 100_000 {
            session.others(tick * 100_000);
            session.host(tick * 100_000, 2, Quat::IDENTITY);
        }
        let parts = session.estimator.parts_status();
        assert_eq!(
            (parts.torso, parts.left, parts.right),
            (Some(leg::WAIST), Some(HOST), Some(leg::RIGHT_ANKLE))
        );
        assert!(usable(&session.estimator));
        session.estimator.take_part_events();
        session
    }

    fn body(&self, at_us: u64) -> leg::Body {
        let mut body = leg::body(self.frozen.unwrap_or(at_us));
        for reference in &mut body.references {
            reference.at_us = at_us;
        }
        for sample in &mut body.samples {
            sample.at_us = at_us;
        }
        body
    }

    fn step(&mut self, sample: TrackerSample, body: &leg::Body) -> EstimateOutput {
        let trackers = [leg::WAIST, leg::LEFT_ANKLE, leg::RIGHT_ANKLE];
        let mut references = body.references_for(sample.dev, &trackers);
        references.extend(self.trackers.values());
        let output = self.estimator.step(sample, &references);
        self.trackers.insert(
            sample.dev,
            Reference {
                id: ReferenceId::Tracker(sample.dev),
                at_us: sample.at_us,
                position: output.position,
                rotation: output.rotation,
                valid: sample.status == 2 && output.phase == Phase::Tracking && output.state == 0,
                worn: None,
            },
        );
        output
    }

    fn others(&mut self, at_us: u64) {
        let body = self.body(at_us);
        for sample in body.samples {
            if sample.dev != HOST {
                let output = self.step(sample, &body);
                assert!(output.events.is_empty(), "{:?}", output.events);
            }
        }
    }

    fn host(&mut self, at_us: u64, status: i8, turn: Quat) -> EstimateOutput {
        let body = self.body(at_us);
        let mut sample = body.samples[1];
        sample.status = status;
        sample.state = u8::from(status != 2);
        sample.rotation = turn * sample.rotation;
        // The dongle's position is stale while only the orientation is known.
        sample.position = if status == 2 {
            sample.position + self.offset
        } else {
            Vec3::new(9.0, 9.0, 9.0)
        };
        self.step(sample, &body)
    }

    /// Both groups of trackers at 100 Hz, over `from..to`.
    fn run(&mut self, from: u64, to: u64, status: i8, turn: impl Fn(u64) -> Quat) -> Vec<Output> {
        (from..to)
            .step_by(10_000)
            .map(|at_us| {
                self.others(at_us);
                (at_us, self.host(at_us, status, turn(at_us)))
            })
            .collect()
    }

    /// The host sends no pose while its tracking restarts.
    fn pause(&mut self, from: u64, to: u64) {
        for at_us in (from..to).step_by(10_000) {
            self.others(at_us);
        }
    }
}

type Output = (u64, EstimateOutput);

/// A ridge model of the full set of references is ready for the host.
fn usable(estimator: &Estimator) -> bool {
    estimator.ridge_status(HOST).is_some_and(|status| {
        status
            .subsets
            .iter()
            .filter(|subset| subset.ready)
            .any(|subset| subset.samples >= estimator.params().ridge_ready_samples)
    })
}

/// Everything learned about the host, and from it by the other trackers: seven
/// pairs, then the ridge subsets.
fn samples(estimator: &Estimator) -> Vec<u64> {
    let mut samples = Vec::new();
    for id in [ReferenceId::Hmd, ReferenceId::Left, ReferenceId::Right] {
        samples.push(pair(estimator, HOST, id));
    }
    for other in OTHERS {
        samples.push(pair(estimator, HOST, ReferenceId::Tracker(other)));
        samples.push(pair(estimator, other, ReferenceId::Tracker(HOST)));
    }
    if let Some(status) = estimator.ridge_status(HOST) {
        samples.extend(status.subsets.iter().map(|subset| subset.samples));
    }
    samples
}

fn pair(estimator: &Estimator, dev: u32, id: ReferenceId) -> u64 {
    estimator
        .pair_status(dev, id)
        .map_or(0, |pair| pair.samples)
}

fn events(outputs: &[Output]) -> Vec<Event> {
    outputs.iter().flat_map(|(_, o)| o.events.clone()).collect()
}

fn kinds(events: &[Event]) -> Vec<(u32, EventKind, Option<ReferenceId>, Option<Reason>)> {
    events
        .iter()
        .map(|e| (e.dev, e.kind, e.reference, e.reason))
        .collect()
}

fn bits(output: &EstimateOutput) -> [u64; 10] {
    let (p, v, q) = (output.position, output.velocity, output.rotation);
    [p.x, p.y, p.z, v.x, v.y, v.z, q.w, q.x, q.y, q.z].map(f64::to_bits)
}

fn assert_same(marked: &[Output], unmarked: &[Output], name: &str) {
    assert_eq!(marked.len(), unmarked.len(), "{name}");
    for ((at_us, a), (_, b)) in marked.iter().zip(unmarked) {
        assert_eq!(bits(a), bits(b), "{name} at {at_us}");
        assert_eq!(
            (a.state, a.phase, a.clamped, &a.events),
            (b.state, b.phase, b.clamped, &b.events),
            "{name} at {at_us}"
        );
    }
}

/// Another basis than the map, as in walkthrough §1.6.
fn unmapped(_: u64) -> Quat {
    Quat::yaw(2.1)
}

fn still(_: u64) -> Quat {
    Quat::IDENTITY
}

/// Turns by 90 degrees over 30 seconds.
fn turning(from: u64) -> impl Fn(u64) -> Quat {
    move |at_us| Quat::yaw((at_us - from) as f64 / (30 * S) as f64 * std::f64::consts::FRAC_PI_2)
}

/// Host change, 6 seconds without poses, 1 second of state 3, then tracking.
fn restarted(session: &mut Session, mark: bool) -> [Vec<Output>; 2] {
    if mark {
        session.estimator.host_changed(HOST, CHANGE);
    }
    session.pause(CHANGE, CHANGE + 6 * S);
    [
        session.run(CHANGE + 6 * S, CHANGE + 7 * S, 3, unmapped),
        session.run(CHANGE + 7 * S, CHANGE + 9 * S, 2, still),
    ]
}

#[test]
fn state_three_after_our_host_change_keeps_every_model_and_the_parts() {
    for gate in [Gate::Turn, Gate::Score] {
        let trained = Session::trained(Params::default(), gate);
        let before = samples(&trained.estimator);
        let parts = trained.estimator.parts_status();
        assert!(before[..7].iter().all(|&count| count > 600), "{before:?}");

        let mut kept = trained.clone();
        let [state3, tracked] = restarted(&mut kept, true);
        assert_eq!(
            kinds(&events(&state3)),
            [(HOST, EventKind::Hold, None, Some(Reason::State3))]
        );
        assert!(
            !events(&tracked)
                .iter()
                .any(|event| event.kind == EventKind::Reset)
        );
        let after = samples(&kept.estimator);
        assert_eq!(before.len(), after.len());
        for (before, after) in before.iter().zip(&after) {
            assert!(after >= before, "{before} -> {after}");
        }
        assert!(kept.estimator.take_part_events().is_empty());
        let now = kept.estimator.parts_status();
        assert_eq!(
            (now.torso, now.left, now.right, now.changes),
            (parts.torso, parts.left, parts.right, parts.changes)
        );
        assert_eq!(
            kept.estimator.take_role_restarts(),
            [RoleRestart {
                at_us: CHANGE + 6 * S,
                dev: HOST,
                since_us: 6 * S,
            }]
        );
        assert!(kept.estimator.take_role_restarts().is_empty());

        // The same reports without the mark are the regression this fixes.
        let mut discarded = trained.clone();
        let [state3, _] = restarted(&mut discarded, false);
        assert!(kinds(&events(&state3)).contains(&(
            HOST,
            EventKind::Reset,
            None,
            Some(Reason::State3)
        )));
        assert_eq!(discarded.estimator.parts_status().torso, None);
        assert!(discarded.estimator.take_role_restarts().is_empty());

        // Two seconds after the return, the next loss uses the kept models.
        let loss = CHANGE + 9 * S;
        for (session, estimates) in [(&mut kept, true), (&mut discarded, false)] {
            let outputs = session.run(loss, loss + 10 * S, 4, turning(loss));
            let used = events(&outputs).iter().any(|event| {
                matches!(event.kind, EventKind::Start | EventKind::Resume)
                    && event.reference.is_some()
            });
            assert_eq!(used, estimates, "{gate:?}");
            assert_eq!(
                outputs.last().unwrap().1.phase == Phase::Estimating,
                estimates,
                "{gate:?}"
            );
        }
    }
}

#[test]
fn the_window_is_inclusive_and_zero_turns_it_off() {
    let trained = Session::trained(Params::default(), Gate::Turn);
    for (elapsed, keeps) in [(0, true), (20 * S, true), (20 * S + 1, false)] {
        let mut session = trained.clone();
        session.estimator.host_changed(HOST, CHANGE);
        let output = session.host(CHANGE + elapsed, 3, unmapped(0));
        assert_eq!(usable(&session.estimator), keeps, "{elapsed}");
        assert_eq!(
            output.events.iter().any(|e| e.kind == EventKind::Reset),
            !keeps,
            "{elapsed}"
        );
    }
    // A pose captured before the change cannot have been caused by it.
    let mut session = trained.clone();
    session.estimator.host_changed(HOST, CHANGE + 1);
    session.host(CHANGE, 3, unmapped(0));
    assert!(!usable(&session.estimator));

    let mut params = Params::default();
    params.set("role_restart_s", "0").unwrap();
    let mut session = Session::trained(params, Gate::Turn);
    session.estimator.host_changed(HOST, CHANGE);
    session.host(CHANGE, 3, unmapped(0));
    assert!(!usable(&session.estimator));
}

#[test]
fn other_state_three_and_connection_or_space_changes_stay_bit_identical() {
    type Change = fn(&mut Session, u64) -> Vec<Event>;
    let cases: [(&str, u64, Change); 7] = [
        ("late", 20 * S + 10_000, |_, _| Vec::new()),
        ("disconnected", 6 * S, |s, at| {
            s.estimator.disconnect_tracker(HOST, at)
        }),
        ("reconnected", 6 * S, |s, at| {
            s.estimator.reset_tracker(HOST, Reason::Reconnect, at)
        }),
        ("uncalibrated", 6 * S, |s, at| {
            s.estimator.set_calibrated(false, at)
        }),
        ("calibrated again", 6 * S, |s, at| {
            s.estimator.reset_all(Reason::Calibration, at)
        }),
        ("space change", 6 * S, |s, at| {
            s.estimator.reset_all(Reason::SpaceChange, at)
        }),
        ("another tracker", 6 * S, |s, at| {
            // Only the tracker which became the host is excused.
            s.estimator.reset_tracker(HOST, Reason::Reconnect, at);
            s.estimator.host_changed(leg::WAIST, at);
            Vec::new()
        }),
    ];
    let trained = Session::trained(Params::default(), Gate::Turn);
    for (name, resumes, change) in cases {
        let run = |mark: bool| {
            let mut session = trained.clone();
            if mark {
                session.estimator.host_changed(HOST, CHANGE);
            }
            session.pause(CHANGE, CHANGE + 3 * S);
            let changed = change(&mut session, CHANGE + 3 * S);
            session.pause(CHANGE + 3 * S, CHANGE + resumes);
            let mut at = CHANGE + resumes;
            let mut outputs = Vec::new();
            for (seconds, status) in [(1, 3), (2, 4), (2, 2), (1, 3), (1, 2)] {
                outputs.extend(session.run(at, at + seconds * S, status, unmapped));
                at += seconds * S;
            }
            assert!(session.estimator.take_role_restarts().is_empty(), "{name}");
            let parts = session.estimator.take_part_events();
            (changed, outputs, parts, samples(&session.estimator))
        };
        let (marked, unmarked) = (run(true), run(false));
        assert_same(&marked.1, &unmarked.1, name);
        assert_eq!(
            (marked.0, marked.2, marked.3),
            (unmarked.0, unmarked.2, unmarked.3),
            "{name}"
        );
        assert!(
            kinds(&events(&marked.1)).contains(&(
                HOST,
                EventKind::Reset,
                None,
                Some(Reason::State3)
            )),
            "{name}"
        );
    }
}

#[test]
fn a_second_state_three_after_tracking_resumed_discards_as_before() {
    let trained = Session::trained(Params::default(), Gate::Turn);
    let mut plain = trained.clone();
    let expected = plain.host(CHANGE, 3, unmapped(0));

    let mut session = trained;
    let [_, tracked] = restarted(&mut session, true);
    assert!(usable(&session.estimator));
    // Still inside the window of the same host change.
    let again = CHANGE + 9 * S;
    let output = session.host(again, 3, unmapped(0));
    assert_eq!(kinds(&output.events), kinds(&expected.events));
    assert_eq!(
        kinds(&output.events)
            .iter()
            .filter(|(dev, kind, id, reason)| {
                (*dev, *kind, *id, *reason) == (HOST, EventKind::Reset, None, Some(Reason::State3))
            })
            .count(),
        1
    );
    assert!(!usable(&session.estimator));
    assert_eq!(session.estimator.parts_status().torso, None);
    // Like every state 3, it holds the position which was passed on last.
    let last = &tracked.last().unwrap().1;
    assert_eq!(bits(&output)[..3], bits(last)[..3]);
    assert_eq!(session.estimator.take_role_restarts().len(), 1);
}

#[test]
fn state_four_holds_without_learning_until_the_first_tracked_pose() {
    for gate in [Gate::Turn, Gate::Score] {
        let mut session = Session::trained(Params::default(), gate);
        let last = session.trackers[&HOST].position;
        session.estimator.host_changed(HOST, CHANGE);
        session.pause(CHANGE, CHANGE + 6 * S);
        let before = samples(&session.estimator);
        let mut outputs = session.run(CHANGE + 6 * S, CHANGE + 7 * S, 3, unmapped);
        let lost = CHANGE + 7 * S;
        outputs.extend(session.run(lost, lost + 30 * S, 4, turning(lost)));
        for (at_us, output) in &outputs {
            assert_eq!(output.position, last, "{at_us}");
            assert_eq!(output.velocity, Vec3::ZERO);
            assert_eq!((output.state, output.phase), (1, Phase::Holding));
        }
        assert_eq!(
            kinds(&events(&outputs)),
            [(HOST, EventKind::Hold, None, Some(Reason::State3))],
            "{gate:?}"
        );
        // Neither its own models nor the others' pairs with it have moved. The
        // session offers it as a reference only once it is tracked again.
        assert!(!session.trackers[&HOST].valid);
        assert_eq!(samples(&session.estimator), before);

        // Learning resumes with the same models after the return.
        let back = lost + 30 * S;
        let outputs = session.run(back, back + 5 * S, 2, still);
        assert_eq!(outputs.last().unwrap().1.phase, Phase::Tracking);
        let after = samples(&session.estimator);
        for id in [ReferenceId::Hmd, ReferenceId::Tracker(leg::WAIST)] {
            assert!(pair(&session.estimator, HOST, id) > 600, "{after:?}");
        }
        assert!(before.iter().zip(&after).all(|(a, b)| b >= a));
        assert!(after[0] > before[0]);
    }
}

#[test]
fn a_restart_which_leaves_and_reenters_state_three_is_one_restart_in_the_window() {
    let trained = Session::trained(Params::default(), Gate::Turn);
    for (second, keeps) in [(15 * S, true), (25 * S, false)] {
        let mut session = trained.clone();
        session.estimator.host_changed(HOST, CHANGE);
        session.pause(CHANGE, CHANGE + 6 * S);
        let mut outputs = session.run(CHANGE + 6 * S, CHANGE + 7 * S, 3, unmapped);
        outputs.extend(session.run(CHANGE + 7 * S, CHANGE + second, 4, unmapped));
        outputs.extend(session.run(CHANGE + second, CHANGE + second + S, 3, unmapped));
        assert_eq!(usable(&session.estimator), keeps, "{second}");
        assert_eq!(session.estimator.take_role_restarts().len(), 1);
        // A state 3 which begins outside the window discards, as designed.
        let reset = events(&outputs)
            .iter()
            .any(|event| event.kind == EventKind::Reset);
        assert_eq!(reset, !keeps, "{second}");
        assert!(outputs.iter().all(|(_, o)| o.phase == Phase::Holding));
    }
}

#[test]
fn an_estimated_loss_stops_at_its_last_position_when_the_restart_begins() {
    // The tracker was already lost when the coordinator chose it.
    let mut session = Session::trained(Params::default(), Gate::Turn);
    let estimated = session.run(CHANGE, CHANGE + 5 * S, 4, turning(CHANGE - 5 * S));
    let last = &estimated.last().unwrap().1;
    assert_eq!(last.phase, Phase::Estimating);
    session.estimator.host_changed(HOST, CHANGE + 5 * S);
    session.pause(CHANGE + 5 * S, CHANGE + 11 * S);
    let from = CHANGE + 11 * S;
    let mut held = session.run(from, from + S, 3, unmapped);
    held.extend(session.run(from + S, from + 2 * S, 4, turning(CHANGE)));
    for (at_us, output) in &held {
        assert_eq!(output.position, last.position, "{at_us}");
        assert_eq!(output.phase, Phase::Holding, "{at_us}");
    }
    assert!(usable(&session.estimator));
}

#[test]
fn positions_stay_continuous_from_before_the_pause_to_the_end_of_the_blend() {
    // (actual movement during the pause, expected steps at 100 Hz)
    for (offset, unmoved) in [(0.0, true), (0.3, false)] {
        let mut session = Session::trained(Params::default(), Gate::Turn);
        session.frozen = Some(CHANGE);
        let mut outputs = session.run(CHANGE, CHANGE + 2 * S, 2, still);
        let changed = CHANGE + 2 * S;
        session.estimator.host_changed(HOST, changed);
        session.pause(changed, changed + 6 * S);
        session.offset = Vec3::new(offset, 0.0, 0.0);
        outputs.extend(session.run(changed + 6 * S, changed + 7 * S, 3, unmapped));
        outputs.extend(session.run(changed + 7 * S, changed + 9 * S, 2, still));
        let steps = outputs
            .windows(2)
            .map(|pair| (pair[1].1.position - pair[0].1.position).norm())
            .fold(0.0, f64::max);
        assert!(steps < 0.05, "{offset}: {steps}");
        assert_eq!(steps == 0.0, unmoved, "{offset}: {steps}");
        assert_eq!(outputs.last().unwrap().1.phase, Phase::Tracking);
        assert!(usable(&session.estimator));
    }
}

#[test]
fn a_change_of_host_without_a_state_three_changes_nothing() {
    let trained = Session::trained(Params::default(), Gate::Turn);
    let run = |mark: bool| {
        let mut session = trained.clone();
        if mark {
            session.estimator.host_changed(HOST, CHANGE);
            session.estimator.host_changed(99, CHANGE);
        }
        let mut outputs = session.run(CHANGE, CHANGE + 5 * S, 2, still);
        let lost = CHANGE + 5 * S;
        outputs.extend(session.run(lost, lost + 10 * S, 4, turning(lost)));
        outputs.extend(session.run(lost + 10 * S, lost + 12 * S, 2, still));
        (outputs, samples(&session.estimator))
    };
    let (marked, unmarked) = (run(true), run(false));
    assert_same(&marked.0, &unmarked.0, "no state 3");
    assert_eq!(marked.1, unmarked.1);
}

/// The runaway stop is off by default, so these switch it on for the session.
fn runaway_session() -> Session {
    let mut session = Session::trained(Params::default(), Gate::Turn);
    session.estimator.set_runaway(true);
    session
}

fn hmd_distance(session: &Session, output: &Output) -> f64 {
    let hmd = session.body(output.0).references[0];
    assert_eq!(hmd.id, ReferenceId::Hmd);
    (output.1.position - hmd.position).norm()
}

#[test]
fn a_restart_ends_a_runaway_stop_and_judges_its_return_with_the_kept_models() {
    for (offset, far) in [(5.0, true), (0.0, false)] {
        let mut session = runaway_session();
        let from = CHANGE + 2 * S;
        session.run(CHANGE, from, 2, still);
        session.offset = Vec3::new(5.0, 0.0, 0.0);
        let stopped = session.run(from, from + S, 2, still);
        assert!(session.estimator.runaway_active(HOST));
        let last = stopped.last().unwrap().1.position;

        // The host change and its state 3 arrive during the stop.
        let changed = from + S;
        session.estimator.host_changed(HOST, changed);
        session.pause(changed, changed + 6 * S);
        let mut held = session.run(changed + 6 * S, changed + 7 * S, 3, unmapped);
        held.extend(session.run(changed + 7 * S, changed + 8 * S, 4, turning(changed)));
        assert!(!session.estimator.runaway_active(HOST));
        assert!(usable(&session.estimator));
        for (at_us, output) in &held {
            assert_eq!(output.position, last, "{at_us}");
            assert_eq!(output.phase, Phase::Holding, "{at_us}");
        }

        session.offset = Vec3::new(offset, 0.0, 0.0);
        let back = changed + 8 * S;
        let returned = session.run(back, back + 2 * S, 2, still);
        let entries: Vec<_> = events(&returned)
            .into_iter()
            .filter(|event| event.kind == EventKind::Runaway)
            .collect();
        assert_eq!(session.estimator.runaway_active(HOST), far);
        if far {
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].at_us, back);
            assert_eq!(entries[0].reason, Some(Reason::Return));
            assert!(entries[0].reference.is_some());
            for output in &returned {
                assert!(hmd_distance(&session, output) <= 2.5, "{}", output.0);
            }
        } else {
            assert!(entries.is_empty(), "{entries:?}");
            assert_eq!(returned.last().unwrap().1.phase, Phase::Tracking);
        }
    }
}

#[test]
fn a_runaway_soon_after_the_restart_is_replaced_by_the_kept_models() {
    let trained = runaway_session();
    for mark in [true, false] {
        let mut session = trained.clone();
        let [_, tracked] = restarted(&mut session, mark);
        assert_eq!(tracked.last().unwrap().1.phase, Phase::Tracking);
        session.offset = Vec3::new(5.0, 0.0, 0.0);
        let from = CHANGE + 9 * S;
        let outputs = session.run(from, from + 3 * S, 2, still);
        assert!(session.estimator.runaway_active(HOST), "{mark}");
        let entry = events(&outputs)
            .into_iter()
            .find(|event| event.kind == EventKind::Runaway)
            .unwrap();
        assert_eq!((entry.at_us, entry.reason), (from, Some(Reason::Far)));
        // Without the mark, nothing learned is left to estimate with.
        assert_eq!(entry.reference.is_some(), mark);
        let expected = if mark { Phase::Runaway } else { Phase::Holding };
        assert_eq!(outputs.last().unwrap().1.phase, expected, "{mark}");
        for output in &outputs {
            assert!(hmd_distance(&session, output) <= 2.5, "{}", output.0);
        }
    }
}
