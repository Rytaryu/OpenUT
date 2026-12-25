use super::*;
use openut_space::estimate::{Event, Params};

fn record(row: Row) -> Record {
    Record {
        row,
        space: None,
        space_snapshot: false,
    }
}

#[test]
fn together_hides_openut_inputs_and_boundary_references_before_the_target_row() {
    use crate::motion_record::{BodyOrigin, Calibration, Pose, Space};
    let transform = Space {
        t: 0,
        cause: SpaceCause::Start,
        axis_map: "+x+y+z".to_owned(),
        calibration: Some(Calibration {
            yaw_rad: 0.0,
            translation: [0.0; 3],
            scale: 1.0,
        }),
        body_rotation: "+x+y+z".to_owned(),
        body_origin: BodyOrigin::Dongle,
        origin_offset: [0.0; 3],
    };
    let pose = |dev, t| Pose {
        t,
        slot: 'A',
        dev: Some(dev),
        seq: 0,
        st: 2,
        fl: 0,
        p: Some([0.1, 0.8, 0.0]),
        q: Some([1.0, 0.0, 0.0, 0.0]),
        v: Some([1.0, 0.0, 0.0]),
        w: Some([0.0; 3]),
        tt: 0,
        out: None,
    };
    let mut context = Context {
        send_velocity: true,
        ..Context::default()
    };
    let mut trained = Estimator::default();
    trained.set_calibrated(true, 0);
    for dev in [1, 2] {
        let value = context
            .convert(&pose(dev, 0), Some(&transform), false)
            .unwrap();
        let output = trained.step(value.sample, &[]);
        context.remember(Key('A', dev), value.sample, &output);
    }
    // Device 2's tracked row at the exact boundary is processed before device
    // 1 opens its interval. Its just-updated reference must still disappear.
    let boundary = pose(2, 100_000);
    let value = context.convert(&boundary, Some(&transform), false).unwrap();
    let output = trained.step(value.sample, &context.refs());
    context.remember(Key('A', 2), value.sample, &output);
    for id in [ReferenceId::Hmd, ReferenceId::Left, ReferenceId::Vr(7)] {
        context.references.insert(
            id,
            Reference {
                id,
                at_us: boundary.t,
                position: Vec3::ZERO,
                rotation: Quat::IDENTITY,
                valid: true,
                worn: None,
            },
        );
    }
    assert!(context.references[&ReferenceId::Tracker(2)].valid);
    let mut source = context.fork(true);
    let mut fork = trained.clone();
    let mut inputs = Vec::new();
    for dev in [1, 2] {
        let value = source
            .convert(&pose(dev, boundary.t), Some(&transform), true)
            .unwrap();
        let refs = source.refs();
        inputs.push((value.sample, refs.clone()));
        let result = fork.step(value.sample, &refs);
        source.remember(Key('A', dev), value.sample, &result);
    }
    for (input, refs) in inputs {
        assert_eq!(input.status, 4);
        assert_eq!(input.state, 1);
        assert_eq!(input.velocity, Vec3::ZERO);
        assert!(
            refs.iter()
                .filter(|r| matches!(r.id, ReferenceId::Tracker(_)))
                .all(|r| !r.valid)
        );
        assert!(
            refs.iter()
                .filter(|r| !matches!(r.id, ReferenceId::Tracker(_)))
                .all(|r| r.valid)
        );
    }
}

#[test]
fn role_swap_replaces_replay_references_before_removing_obsolete_owners() {
    use crate::motion_record::{Vr, VrDevice};
    let controller = |i, hand, x| {
        VrDevice::new(i, DeviceClass::Controller, Some(hand), true, true, 200)
            .with_pose([x, 1.0, 0.0], [1.0, 0.0, 0.0, 0.0])
    };
    let mut context = Context::default();
    let mut estimator = Estimator::default();
    for (t, hands) in [
        (10, [(Hand::Left, 0.1), (Hand::Right, 0.2)]),
        (20, [(Hand::Right, 0.3), (Hand::Left, 0.4)]),
    ] {
        context.before_row(
            &record(Row::Vr(Vr {
                t,
                dev: hands
                    .into_iter()
                    .enumerate()
                    .map(|(index, (hand, x))| controller(index as u32 + 1, hand, x))
                    .collect(),
            })),
            &mut estimator,
        );
    }
    for (id, x) in [(ReferenceId::Left, 0.4_f32), (ReferenceId::Right, 0.3_f32)] {
        assert_eq!(context.references[&id].at_us, 20);
        assert_eq!(context.references[&id].position.x, f64::from(x));
    }
}

#[test]
fn steamvr_disconnect_resets_all_replay_learning_including_tracker_references() {
    use crate::motion_record::SteamVr;
    use openut_space::estimate::Method;

    let mut context = Context::default();
    let mut estimator = Estimator::default();
    estimator.set_method(Method::Ridge);
    estimator.set_calibrated(true, 0);
    for t in (0..=2_000_000).step_by(100_000) {
        let mut sample = value(t, 2).sample;
        sample.position = Vec3::new(0.0, 1.0, 0.0);
        let refs = [
            Reference {
                id: ReferenceId::Hmd,
                at_us: t,
                position: Vec3::new(0.0, 1.7, 0.0),
                rotation: Quat::IDENTITY,
                valid: true,
                worn: Some(true),
            },
            Reference {
                id: ReferenceId::Tracker(2),
                at_us: t,
                position: Vec3::new(0.2, 1.0, 0.0),
                rotation: Quat::IDENTITY,
                valid: true,
                worn: None,
            },
        ];
        estimator.step(sample, &refs);
    }
    assert!(estimator.pair_status(1, ReferenceId::Tracker(2)).is_some());
    assert!(estimator.ridge_status(1).unwrap().subsets[0].samples > 0);
    context.before_row(
        &record(Row::SteamVr(SteamVr {
            t: 2_100_000,
            event: SteamVrEvent::Disconnected,
            cause: None,
        })),
        &mut estimator,
    );
    assert!(estimator.pair_status(1, ReferenceId::Tracker(2)).is_none());
    assert!(estimator.ridge_status(1).is_none());
}

#[test]
fn only_unchanged_segment_snapshots_preserve_replay_learning() {
    use crate::motion_record::{BodyOrigin, Calibration};
    use openut_space::estimate::Method;

    for cause in [
        SpaceCause::Calibration,
        SpaceCause::File,
        SpaceCause::SpaceChange,
    ] {
        let transform = Space {
            t: 0,
            cause,
            axis_map: "+x+y+z".to_owned(),
            calibration: Some(Calibration {
                yaw_rad: 0.0,
                translation: [0.0; 3],
                scale: 1.0,
            }),
            body_rotation: "+x+y+z".to_owned(),
            body_origin: BodyOrigin::Dongle,
            origin_offset: [0.0; 3],
        };
        let mut context = Context::default();
        let mut estimator = Estimator::default();
        estimator.set_method(Method::Ridge);
        let mut initial = record(Row::Space(transform.clone()));
        initial.space_snapshot = true;
        assert!(context.before_row(&initial, &mut estimator));
        for t in (0..=2_000_000).step_by(100_000) {
            let mut sample = value(t, 2).sample;
            sample.position = Vec3::new(0.0, 1.0, 0.0);
            estimator.step(
                sample,
                &[Reference {
                    id: ReferenceId::Hmd,
                    at_us: t,
                    position: Vec3::new(0.0, 1.7, 0.0),
                    rotation: Quat::IDENTITY,
                    valid: true,
                    worn: Some(true),
                }],
            );
        }
        let pair_samples = estimator.pair_status(1, ReferenceId::Hmd).unwrap().samples;
        let ridge_samples = estimator.ridge_status(1).unwrap().subsets[0].samples;
        assert!(pair_samples > 0);
        assert!(ridge_samples > 0);

        let mut repeated = transform.clone();
        // The recorder rewrites snapshot time to the latest main-thread row.
        repeated.t = 2_100_000;
        let mut snapshot = record(Row::Space(repeated.clone()));
        snapshot.space_snapshot = true;
        assert!(!context.before_row(&snapshot, &mut estimator));
        assert_eq!(
            estimator.pair_status(1, ReferenceId::Hmd).unwrap().samples,
            pair_samples
        );
        assert_eq!(
            estimator.ridge_status(1).unwrap().subsets[0].samples,
            ridge_samples
        );

        // A real event can trigger rotation and follow its identical snapshot.
        // Its source position, rather than its values or timestamp, distinguishes it.
        let mut event_context = context.clone();
        let mut event_estimator = estimator.clone();
        assert!(event_context.before_row(&record(Row::Space(repeated)), &mut event_estimator));
        assert!(event_estimator.pair_status(1, ReferenceId::Hmd).is_none());
        assert!(event_estimator.ridge_status(1).is_none());

        let mut changed = transform;
        changed.t = 2_200_000;
        changed.origin_offset[0] = 0.1;
        let mut snapshot = record(Row::Space(changed));
        snapshot.space_snapshot = true;
        assert!(context.before_row(&snapshot, &mut estimator));
        assert!(estimator.pair_status(1, ReferenceId::Hmd).is_none());
        assert!(estimator.ridge_status(1).is_none());
    }
}

fn value(t: u64, status: i8) -> Converted {
    Converted {
        sample: TrackerSample {
            dev: 1,
            at_us: t,
            status,
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            velocity: Vec3::ZERO,
            state: if status == 2 { 0 } else { 1 },
        },
        truth: Vec3::ZERO,
        hold: Vec3::ZERO,
        raw_velocity: Vec3::new(2.0, 0.0, 0.0),
    }
}
fn output(t: u64, detection: bool) -> EstimateOutput {
    EstimateOutput {
        position: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        velocity: Vec3::ZERO,
        state: 0,
        phase: if detection {
            Phase::Runaway
        } else {
            Phase::Tracking
        },
        events: if detection {
            vec![Event {
                at_us: t,
                dev: 1,
                kind: EventKind::Runaway,
                reference: Some(ReferenceId::Hmd),
                score_mm: Some(1),
                offset_mm: 700,
                reason: None,
            }]
        } else {
            Vec::new()
        },
        clamped: false,
    }
}

#[test]
fn state3_only_does_not_confirm_detection_or_count_as_fast_real_loss() {
    let estimator = Estimator::default();
    let mut tracker = ActualTracker::default();
    tracker.add(&value(0, 2), &output(0, true), &estimator);
    tracker.unusable(100_000, 3);
    tracker.add(&value(200_000, 2), &output(200_000, false), &estimator);
    for i in 3..=110 {
        tracker.add(
            &value(i * 100_000, 2),
            &output(i * 100_000, false),
            &estimator,
        );
    }
    assert_eq!(tracker.runaway.detections, 1);
    assert_eq!(tracker.runaway.unconfirmed_within_10s, 1);
    assert_eq!(tracker.runaway.fast_losses, 0);
    assert!(tracker.losses.is_empty());
}

#[test]
fn real_state4_confirms_detection_even_if_its_quaternion_is_missing() {
    let estimator = Estimator::default();
    let mut tracker = ActualTracker::default();
    tracker.add(&value(0, 2), &output(0, true), &estimator);
    tracker.unusable(100_000, 3);
    tracker.unusable(200_000, 4);
    tracker.add(&value(300_000, 2), &output(300_000, false), &estimator);
    assert_eq!(tracker.runaway.fast_losses, 1);
    assert_eq!(tracker.runaway.fast_losses_detected, 1);
    assert_eq!(tracker.runaway.unconfirmed_within_10s, 0);
    assert_eq!(tracker.losses[">=1m/s/<1s"][0].duration, 0.2);
}

#[test]
fn a_stop_which_goes_on_after_a_loss_is_neither_a_detection_nor_unconfirmed() {
    use openut_space::estimate::Reason;
    let estimator = Estimator::default();
    for (reason, counted) in [
        (Reason::Far, 1),
        (Reason::Return, 1),
        (Reason::Continued, 0),
    ] {
        let mut tracker = ActualTracker::default();
        let mut entry = output(0, true);
        entry.events[0].reason = Some(reason);
        tracker.add(&value(0, 2), &entry, &estimator);
        for i in 1..=110 {
            tracker.add(
                &value(i * 100_000, 2),
                &output(i * 100_000, false),
                &estimator,
            );
        }
        assert_eq!(tracker.runaway.detections, counted, "{reason:?}");
        assert_eq!(tracker.runaway.unconfirmed_within_10s, counted);
        // The next fast loss is not credited to the continued stop either.
        tracker.add(&value(11_100_000, 2), &entry, &estimator);
        tracker.unusable(11_200_000, 4);
        assert_eq!(tracker.runaway.fast_losses, 1);
        assert_eq!(tracker.runaway.fast_losses_detected, counted);
    }
}

#[test]
fn a_tracked_pose_held_outside_a_stop_is_still_an_unexplained_difference() {
    let estimator = Estimator::default();
    assert!(!estimator.runaway_active(1));
    let mut tracker = ActualTracker::default();
    for (i, phase) in [
        Phase::Holding,
        Phase::Tracking,
        Phase::Blending,
        Phase::Runaway,
    ]
    .into_iter()
    .enumerate()
    {
        let t = i as u64 * 100_000;
        let mut moved = output(t, false);
        moved.phase = phase;
        moved.position = Vec3::new(0.001, 0.0, 0.0);
        tracker.add(&value(t, 2), &moved, &estimator);
    }
    let tracking = &tracker.tracking;
    assert_eq!(tracking.poses, 4);
    assert_eq!(tracking.differences_other, 2);
    assert_eq!(tracking.differences_blending, 1);
    assert_eq!(tracking.differences_runaway, 1);
}

#[test]
fn missing_follow_up_is_not_a_false_positive_observation() {
    let estimator = Estimator::default();
    for unusable in [false, true] {
        let mut tracker = ActualTracker::default();
        tracker.add(&value(0, 2), &output(0, true), &estimator);
        if unusable {
            tracker.unusable(100_000_000, -1);
        } else {
            tracker.add(
                &value(100_000_000, 2),
                &output(100_000_000, false),
                &estimator,
            );
        }
        assert_eq!(tracker.runaway.unconfirmed_within_10s, 0);
        assert!(tracker.pending_detections.is_empty());
    }
}

#[test]
fn start_offset_uses_the_selected_pairs_sigma_threshold() {
    let params = Params {
        // The alternating 0.4 m jumps deliberately exercise the legacy sigma.
        learn_guard: 0.0,
        start_m: 0.6,
        start_sigma: 5.0,
        outlier_m: 10.0,
        outlier_sigma: 100.0,
        ..Params::default()
    };
    let mut estimator = Estimator::new(params).unwrap();
    estimator.set_calibrated(true, 0);
    for i in 0..1000 {
        let t = i * 100_000;
        let mut sample = value(t, 2).sample;
        sample.position = Vec3::new(if i % 2 == 0 { 0.2 } else { -0.2 }, 1.0, 0.0);
        estimator.step(
            sample,
            &[Reference {
                id: ReferenceId::Hmd,
                at_us: t,
                position: Vec3::new(0.0, 1.7, 0.0),
                rotation: Quat::IDENTITY,
                valid: true,
                worn: None,
            }],
        );
    }
    let pair = estimator.pair_status(1, ReferenceId::Hmd).unwrap();
    assert!(pair.sigma_m * 5.0 > 0.8, "sigma={}", pair.sigma_m);
    let mut tracker = ActualTracker::default();
    tracker.add(
        &value(100_000_000, 2),
        &output(100_000_000, false),
        &estimator,
    );
    let mut loss_output = output(100_100_000, false);
    loss_output.phase = Phase::Estimating;
    loss_output.events.push(Event {
        at_us: 100_100_000,
        dev: 1,
        kind: EventKind::Start,
        reference: Some(ReferenceId::Hmd),
        score_mm: Some(1),
        offset_mm: 800,
        reason: None,
    });
    tracker.add(&value(100_100_000, 4), &loss_output, &estimator);
    assert!(!tracker.active.as_ref().unwrap().runaway);
}

#[test]
fn fallback_only_windows_do_not_count_as_out_of_score_model_windows() {
    let artificial = Artificial {
        length: 10 * SECOND,
        intervals: vec![Interval {
            estimate: ErrorSum {
                count: 1,
                ..ErrorSum::default()
            },
            clamped: true,
            switched: true,
            fixing: true,
            ..Interval::default()
        }],
        ..Artificial::default()
    };
    let report = artificial.report();
    assert_eq!(report.accepted, 1);
    assert_eq!(report.model_intervals, 0);
    assert_eq!(report.clamped_intervals, 0);
    assert_eq!(report.switched_or_held_intervals, 0);
    assert_eq!(report.offset_fixing_intervals, 0);
}
