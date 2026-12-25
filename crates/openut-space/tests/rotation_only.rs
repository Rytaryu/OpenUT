//! HO-1: orientations stay continuous while a loss passes through state 3.

use openut_space::{HeldPose, Pose, PoseHold, Quat, Vec3};

const STEP_US: u64 = 8_000;
const POSITION: Vec3 = Vec3::new(1.0, 2.0, 3.0);

/// The true orientation in map coordinates, 8 ms apart.
fn motion(step: usize) -> Quat {
    let t = step as f64 * 0.008;
    Quat::yaw(0.9 * t) * about(Vec3::new(0.6, 0.0, 0.8), 0.4 + 0.5 * (3.0 * t).sin())
}

fn about(axis: Vec3, radians: f64) -> Quat {
    let (sin, cos) = (radians * 0.5).sin_cos();
    let axis = axis * (sin / axis.norm());
    Quat::new(cos, axis.x, axis.y, axis.z)
}

fn bases() -> [Quat; 2] {
    [
        Quat::yaw(175_f64.to_radians()),
        about(Vec3::new(1.0, 1.0, 1.0), 120_f64.to_radians()),
    ]
}

fn angle(first: Quat, second: Quat) -> f64 {
    let turn = first.conjugate() * second;
    2.0 * Vec3::new(turn.x, turn.y, turn.z).norm().atan2(turn.w.abs())
}

#[derive(Clone, Copy, Debug)]
struct Step {
    status: i8,
    truth: Quat,
    received: Quat,
    held: HeldPose,
}

impl Step {
    fn passed_on(self) -> Quat {
        match self.held {
            HeldPose::Tracked(pose) | HeldPose::RotationOnly(pose) => pose.rotation,
            HeldPose::Invalid => panic!("no pose was passed on: {self:?}"),
        }
    }
}

fn feed(hold: &mut PoseHold, at_us: u64, status: i8, rotation: Quat) -> HeldPose {
    // Like the runtime, which has no pose to apply in the other states.
    hold.observe_report(at_us, status);
    if !matches!(status & 0x0f, 2..=4) {
        return HeldPose::Invalid;
    }
    hold.apply(
        status,
        Pose {
            position: if status & 0x0f == 2 {
                POSITION
            } else {
                Vec3::ZERO
            },
            rotation,
        },
    )
}

/// Feeds runs of (status, reports, basis), one report every 8 ms.
fn run(hold: &mut PoseHold, runs: &[(i8, usize, Quat)]) -> Vec<Step> {
    let reports = runs
        .iter()
        .flat_map(|&(status, count, basis)| std::iter::repeat_n((status, basis), count));
    reports
        .enumerate()
        .map(|(index, (status, basis))| {
            let truth = motion(index);
            let received = basis * truth;
            Step {
                status,
                truth,
                received,
                held: feed(hold, index as u64 * STEP_US, status, received),
            }
        })
        .collect()
}

fn assert_near(actual: Quat, expected: Quat, tolerance: f64) {
    let difference = angle(actual, expected);
    assert!(difference <= tolerance, "{difference} rad > {tolerance}");
}

fn rotation_bits(q: Quat) -> [u64; 4] {
    [q.w, q.x, q.y, q.z].map(f64::to_bits)
}

#[test]
fn state_three_follows_the_map_orientation_in_any_constant_basis() {
    let id = Quat::IDENTITY;
    // The same basis must also lose no more than one report of rotation.
    for basis in bases().into_iter().chain([id]) {
        for before in [
            &[(2, 5, id), (4, 7, id)][..],
            // Without state 4 in between.
            &[(2, 5, id)][..],
        ] {
            let first = before.iter().map(|run| run.1).sum::<usize>();
            let runs = [before, &[(3, 60, basis), (2, 5, id)]].concat();
            let steps = run(&mut PoseHold::default(), &runs);
            let one_report = angle(steps[first - 1].truth, steps[first].truth);
            assert!(one_report > 1e-3, "the motion must exercise the bound");
            assert_near(steps[first].passed_on(), steps[first - 1].passed_on(), 1e-9);
            for (index, step) in steps.iter().enumerate() {
                if step.status == 3 {
                    assert!(matches!(step.held, HeldPose::RotationOnly(pose)
                        if pose.position == POSITION));
                    assert_near(step.passed_on(), step.truth, one_report + 1e-6);
                } else {
                    // Tracking and a plain state 4 keep every received bit,
                    // including the first report after the return.
                    assert_eq!(
                        rotation_bits(step.passed_on()),
                        rotation_bits(step.received),
                        "report {index}"
                    );
                }
            }
        }
    }
}

#[test]
fn state_four_after_state_three_is_linked_again_until_tracking_returns() {
    let id = Quat::IDENTITY;
    for basis in bases() {
        // The later state 4 can arrive in either basis.
        for later in [id, basis] {
            let steps = run(
                &mut PoseHold::default(),
                &[
                    (2, 5, id),
                    (4, 5, id),
                    (3, 20, basis),
                    (4, 20, later),
                    (2, 2, id),
                    (4, 3, id),
                ],
            );
            assert_near(steps[30].passed_on(), steps[29].passed_on(), 1e-9);
            for pair in steps[30..50].windows(2) {
                let received = pair[0].received.conjugate() * pair[1].received;
                let passed_on = pair[0].passed_on().conjugate() * pair[1].passed_on();
                assert_near(passed_on, received, 1e-9);
            }
            assert_eq!(
                steps[50].held,
                HeldPose::Tracked(Pose {
                    position: POSITION,
                    rotation: steps[50].received,
                })
            );
            // The next loss starts without a correction.
            for step in &steps[52..] {
                assert_eq!(
                    rotation_bits(step.passed_on()),
                    rotation_bits(step.received)
                );
            }
        }
    }
}

#[test]
fn state_three_before_any_tracking_stays_invalid_and_leaves_no_record() {
    let mut hold = PoseHold::default();
    let steps = run(
        &mut hold,
        &[
            (3, 10, bases()[0]),
            (4, 3, Quat::IDENTITY),
            (2, 2, Quat::IDENTITY),
        ],
    );
    assert!(
        steps[..13]
            .iter()
            .all(|step| step.held == HeldPose::Invalid)
    );
    assert!(matches!(steps[13].held, HeldPose::Tracked(_)));
    assert_eq!(hold.take_returned_loss(), None);
    assert_eq!(hold.take_open_loss(), None);
}

#[test]
fn statuses_without_a_pose_keep_the_last_orientation_for_the_next_link() {
    let id = Quat::IDENTITY;
    let [first, second] = bases();
    for next in [3, 4] {
        let steps = run(
            &mut PoseHold::default(),
            &[
                (2, 3, id),
                (3, 5, first),
                (1, 2, id),
                (0, 2, id),
                (-1, 2, id),
                // The dongle can come back in yet another basis.
                (next, 5, second),
            ],
        );
        assert!(
            steps[8..14]
                .iter()
                .all(|step| step.held == HeldPose::Invalid)
        );
        assert_near(steps[14].passed_on(), steps[7].passed_on(), 1e-9);
        for pair in steps[14..].windows(2) {
            assert_near(
                pair[0].passed_on().conjugate() * pair[1].passed_on(),
                pair[0].received.conjugate() * pair[1].received,
                1e-9,
            );
        }
    }
    // Without state 3 the same interruption still passes state 4 through.
    let steps = run(
        &mut PoseHold::default(),
        &[(2, 3, id), (4, 3, id), (1, 2, id), (4, 3, id)],
    );
    for step in &steps[8..] {
        assert_eq!(rotation_bits(step.passed_on()), rotation_bits(step.truth));
    }
}

#[test]
fn upper_status_flags_do_not_split_a_run_of_state_three() {
    let id = Quat::IDENTITY;
    let basis = bases()[0];
    let plain = run(
        &mut PoseHold::default(),
        &[(2, 3, id), (4, 2, id), (3, 6, basis), (4, 3, id)],
    );
    let mut hold = PoseHold::default();
    let flagged = run(
        &mut hold,
        &[
            (18, 3, id),
            (20, 2, id),
            (19, 2, basis),
            (3, 2, basis),
            (0x23, 2, basis),
            (20, 3, id),
        ],
    );
    for (plain, flagged) in plain.iter().zip(&flagged) {
        assert_eq!(plain.held, flagged.held);
    }
    assert_eq!(hold.take_open_loss().unwrap().total_us, 6 * STEP_US);
}

#[test]
fn a_finished_loss_reports_its_four_angles_and_state_three_time_once() {
    let id = Quat::IDENTITY;
    for basis in bases() {
        let mut hold = PoseHold::default();
        let steps = run(
            &mut hold,
            &[(2, 5, id), (4, 7, id), (3, 60, basis), (2, 1, id)],
        );
        let loss = hold.take_returned_loss().unwrap();
        assert_eq!(hold.take_returned_loss(), None);
        assert_eq!(hold.take_open_loss(), None);
        assert_eq!(loss.total_us, 60 * STEP_US);
        let close = |actual: f64, expected: f64| assert!((actual - expected).abs() < 1e-9);
        close(loss.start_rad, angle(steps[11].truth, steps[12].received));
        let largest = steps[12..72]
            .windows(2)
            .map(|pair| angle(pair[0].truth, pair[1].truth))
            .fold(0.0, f64::max);
        close(loss.max_step_rad.unwrap(), largest);
        let returned = loss.returned.unwrap();
        close(
            returned.linked_rad,
            angle(steps[71].passed_on(), steps[72].truth),
        );
        close(
            returned.received_rad,
            angle(steps[71].received, steps[72].truth),
        );
        // The numbers the app log is read for: the received orientation jumps,
        // while the linked one is off by about two reports of rotation.
        assert!(loss.start_rad > 119_f64.to_radians());
        assert!(returned.received_rad > 119_f64.to_radians());
        assert!(returned.linked_rad < 2_f64.to_radians());
    }
}

#[test]
fn one_loss_with_two_runs_of_state_three_gives_one_summed_record() {
    let id = Quat::IDENTITY;
    let basis = bases()[0];
    let mut hold = PoseHold::default();
    let steps = run(
        &mut hold,
        &[
            (2, 2, id),
            (3, 1, basis),
            (4, 4, id),
            (3, 2, basis),
            (1, 1, id),
            (2, 1, id),
        ],
    );
    let loss = hold.take_returned_loss().unwrap();
    assert_eq!(loss.total_us, 3 * STEP_US);
    let start = angle(steps[1].truth, steps[2].received);
    assert!((loss.start_rad - start).abs() < 1e-9);
    // State 3 to 4 changes the basis, so only the second run has neighbours.
    let step = angle(steps[7].truth, steps[8].truth);
    assert!((loss.max_step_rad.unwrap() - step).abs() < 1e-9);
    // The return is measured from the last orientation passed on, before state 1.
    let returned = loss.returned.unwrap();
    assert!(
        (returned.linked_rad - angle(steps[8].passed_on(), steps[10].truth)).abs() < 1e-9,
        "{returned:?}"
    );

    // A loss ended by its owner is not recorded a second time.
    let mut hold = PoseHold::default();
    run(&mut hold, &[(2, 2, id), (3, 1, basis)]);
    let open = hold.take_open_loss().unwrap();
    assert_eq!((open.max_step_rad, open.returned), (None, None));
    for status in [4, 3, 3, 2] {
        feed(&mut hold, 1_000_000, status, id);
    }
    assert_eq!(hold.take_open_loss(), None);
    assert_eq!(hold.take_returned_loss(), None);
}

#[test]
fn unusable_orientations_and_reversed_time_do_not_change_the_link() {
    let id = Quat::IDENTITY;
    let basis = bases()[1];
    let mut expected = PoseHold::default();
    let mut actual = PoseHold::default();
    let statuses = [2, 4, 3, 3, 3, 4, 4, 3, 2, 4];
    for (index, status) in statuses.into_iter().enumerate() {
        let rotation = if status == 3 { basis } else { id } * motion(index);
        let at_us = 1_000_000 + index as u64 * STEP_US;
        let wanted = feed(&mut expected, at_us, status, rotation);
        // Bad input for every status, just before and just after a change.
        for bad in [
            Quat::new(0.0, 0.0, 0.0, 0.0),
            Quat::new(f64::NAN, 0.0, 0.0, 1.0),
            Quat::new(1.0, f64::INFINITY, 0.0, 0.0),
        ] {
            assert_eq!(feed(&mut actual, at_us, status, bad), HeldPose::Invalid);
        }
        // The receive clock jumps back on every other report.
        let at_us = if index % 2 == 0 { at_us } else { index as u64 };
        assert_eq!(feed(&mut actual, at_us, status, rotation), wanted);
    }
    let expected = expected.take_returned_loss().unwrap();
    let actual = actual.take_returned_loss().unwrap();
    assert_eq!(actual.start_rad, expected.start_rad);
    assert_eq!(actual.max_step_rad, expected.max_step_rad);
    assert_eq!(actual.returned, expected.returned);
    assert!(actual.total_us <= expected.total_us);
}
