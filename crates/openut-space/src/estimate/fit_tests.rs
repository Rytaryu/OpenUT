use super::*;

fn params() -> Params {
    Params {
        fit_watch: 1.0,
        ..Params::default()
    }
}
fn status() -> PartStatus {
    PartStatus {
        torso: Some(1),
        left: Some(2),
        right: Some(3),
        ..PartStatus::default()
    }
}
fn poses(at_us: u64) -> (TrackerSample, BTreeMap<ReferenceId, Reference>) {
    let poses = [
        (ReferenceId::Hmd, Vec3::new(0.0, 1.7, 0.0)),
        (ReferenceId::Tracker(2), Vec3::new(-0.15, 0.1, 0.0)),
        (ReferenceId::Tracker(3), Vec3::new(0.15, 0.1, 0.0)),
    ];
    let refs = poses
        .into_iter()
        .map(|(id, position)| {
            (
                id,
                Reference {
                    id,
                    at_us,
                    position,
                    rotation: Quat::IDENTITY,
                    valid: true,
                    worn: Some(true),
                },
            )
        })
        .collect();
    (
        TrackerSample {
            dev: 1,
            at_us,
            status: 2,
            position: Vec3::new(0.0, 1.0, 0.0),
            rotation: Quat::IDENTITY,
            velocity: Vec3::ZERO,
            state: 0,
        },
        refs,
    )
}
fn run(
    watch: &mut FitWatch,
    start: u64,
    end: u64,
    change: impl Fn(u64, &mut TrackerSample, &mut BTreeMap<ReferenceId, Reference>),
) {
    for tick in start..=end {
        let (mut sample, mut refs) = poses(tick * 100_000);
        change(tick, &mut sample, &mut refs);
        watch.observe(sample, &refs, status(), true, &params());
    }
}

#[test]
fn fifth_eligible_pose_creates_and_five_more_matching_poses_confirm() {
    let mut watch = FitWatch::default();
    run(&mut watch, 0, 209, |_, _, _| {});
    assert_eq!(watch.status(Part::Torso).created, 0);
    run(&mut watch, 210, 210, |_, _, _| {});
    assert_eq!(watch.status(Part::Torso).created, 1);
    assert!(!watch.confirmed(Part::Torso));
    run(&mut watch, 211, 459, |_, _, _| {});
    assert!(!watch.confirmed(Part::Torso));
    run(&mut watch, 460, 460, |_, _, _| {});
    assert!(watch.confirmed(Part::Torso));
    assert_eq!(watch.take_events().len(), 3);
}

#[test]
fn standing_gap_vote_position_rotation_and_complete_assignment_gates_are_independent() {
    for case in ["vote", "position", "rotation", "chair", "assignment", "hmd"] {
        let mut watch = FitWatch::default();
        for tick in 0..600 {
            let (mut sample, mut refs) = poses(tick * 100_000);
            let mut parts = status();
            match case {
                "position" => sample.position.x = if tick % 2 == 0 { 0.0 } else { 0.021 },
                "rotation" => {
                    sample.rotation = Quat::yaw(if tick % 2 == 0 {
                        0.0
                    } else {
                        3.1_f64.to_radians()
                    })
                }
                "chair" => sample.position.z = 0.5,
                "assignment" => parts.right = None,
                "hmd" => {
                    refs.remove(&ReferenceId::Hmd);
                }
                _ => (),
            }
            watch.observe(sample, &refs, parts, case != "vote", &params());
        }
        assert_eq!(watch.status(Part::Torso).created, 0, "{case}");
    }
}

#[test]
fn upright_shins_seated_for_an_hour_never_create_a_baseline() {
    let mut watch = FitWatch::default();
    run(&mut watch, 0, 36_000, |_, sample, refs| {
        sample.position = Vec3::new(0.0, 0.65, 0.5);
        refs.get_mut(&ReferenceId::Hmd).unwrap().position.y = 1.1;
    });
    assert!(watch.parts.is_empty());
}

#[test]
fn mismatch_restarts_initial_candidate_at_that_sample() {
    let mut watch = FitWatch::default();
    run(&mut watch, 0, 309, |tick, sample, _| {
        if tick >= 160 {
            sample.position.y -= 0.10;
        }
    });
    assert_eq!(watch.status(Part::Torso).created, 0);
    // The jump at 16 s needs a fresh stationary second; its fifth candidate is at 37.1 s.
    run(&mut watch, 310, 371, |_, sample, _| {
        sample.position.y -= 0.10
    });
    assert_eq!(watch.status(Part::Torso).created, 1);
    assert_eq!(
        watch.parts[&Part::Torso]
            .baseline
            .as_ref()
            .unwrap()
            .height_m,
        0.9
    );
}

#[test]
fn head_turn_45_degrees_is_common_yaw_but_one_45_degree_strap_turn_is_refit() {
    let mut watch = FitWatch::default();
    run(&mut watch, 0, 500, |_, _, _| {});
    run(&mut watch, 501, 1500, |tick, _, refs| {
        refs.get_mut(&ReferenceId::Hmd).unwrap().rotation = Quat::yaw(45_f64.to_radians());
        if tick >= 1200 {
            refs.get_mut(&ReferenceId::Tracker(2)).unwrap().rotation =
                Quat::yaw(45_f64.to_radians());
        }
    });
    assert_eq!(watch.status(Part::Torso).refits, 0);
    assert_eq!(watch.status(Part::Right).refits, 0);
    assert_eq!(watch.status(Part::Left).refits, 1);
}

#[test]
fn lower_hmd_never_changes_baseline_and_higher_hmd_rebuilds_after_ten_poses() {
    for seated_s in [50, 3000] {
        let mut watch = FitWatch::default();
        run(&mut watch, 0, 500, |_, _, refs| {
            refs.get_mut(&ReferenceId::Hmd).unwrap().position.y = 1.3
        });
        run(&mut watch, 501, (50 + seated_s) * 10, |_, sample, refs| {
            sample.position.z = 0.5;
            refs.get_mut(&ReferenceId::Hmd).unwrap().position.y = 1.3;
        });
        let start = (50 + seated_s) * 10 + 1;
        run(&mut watch, start, start + 459, |_, _, _| {});
        assert_eq!(watch.status(Part::Torso).rebuilt, 0);
        run(&mut watch, start + 460, start + 470, |_, _, _| {});
        assert_eq!(watch.status(Part::Torso).rebuilt, 1);
        assert_eq!(watch.status(Part::Torso).refits, 0);
        run(&mut watch, start + 471, start + 1100, |_, _, refs| {
            refs.get_mut(&ReferenceId::Hmd).unwrap().position.y = 1.2
        });
        assert_eq!(
            watch.parts[&Part::Torso]
                .baseline
                .as_ref()
                .unwrap()
                .hmd_height_m,
            1.7
        );
    }
}

#[test]
fn baseline_validation_and_scatter_thresholds_are_bounded() {
    let mut watch = FitWatch::default();
    run(&mut watch, 0, 1100, |_, _, _| {});
    let mut baseline = watch.parts[&Part::Torso].baseline.clone().unwrap();
    assert!(baseline.valid());
    baseline.scatter = [100.0; 4];
    assert_eq!(baseline.limits(&params()), [0.06, 30.0, 60.0, 0.06]);
    for value in [-1.0, f64::NAN, f64::INFINITY] {
        let mut invalid = baseline.clone();
        invalid.scatter[3] = value;
        assert!(!invalid.valid());
    }
    baseline.up.x = f64::NAN;
    assert!(!baseline.valid());
}

fn coupled_height_samples(torso_moves: bool, hmd_moves: bool) -> FitBaseline {
    let samples = (0..20)
        .map(|i| {
            let movement = if i % 2 == 0 { -0.02 } else { 0.02 };
            FitBaseline {
                height_m: 1.0 + if torso_moves { movement } else { 0.0 },
                hmd_height_m: 1.7 + if hmd_moves { movement } else { 0.0 },
                up: UP,
                forward: Vec3::new(0.0, 0.0, -1.0),
                scatter: [0.0; 4],
                samples: 1,
            }
        })
        .collect();
    aggregate(&samples)
}

#[test]
fn torso_absolute_scatter_does_not_relax_a_stable_hmd_relative_height() {
    // Both heights move together: only absolute height has a nonzero MAD.
    let saved = coupled_height_samples(true, true);
    assert!((saved.scatter[0] - 0.02).abs() < 1e-12);
    assert!(saved.scatter[3] < 1e-12);
    assert_eq!(saved.limits(&params()), [0.06, 15.0, 30.0, 0.03]);
    let mut now = saved.clone();
    now.height_m += 0.08;
    now.hmd_height_m += 0.03;
    now.scatter = [0.0; 4];
    // The 3 cm HMD change is comparable. Absolute difference is 8 cm and
    // relative difference 5 cm; neither meets its own 6/3 cm threshold.
    assert!(!saved.matches(&now, Part::Torso, &params()));

    // Median(HMD - torso) is not generally median(HMD) - median(torso).
    // Thirteen of these twenty relative heights are constant at 0.70 m.
    let samples = (0..20)
        .map(|i| {
            let (height_m, hmd_height_m) = match i {
                0..7 => (1.0, 1.70),
                7..14 => (1.0, 1.72),
                _ => (1.02, 1.72),
            };
            FitBaseline {
                height_m,
                hmd_height_m,
                scatter: [0.0; 4],
                samples: 1,
                ..saved.clone()
            }
        })
        .collect();
    let asymmetric = aggregate(&samples);
    assert!((asymmetric.hmd_height_m - asymmetric.height_m - 0.72).abs() < 1e-12);
    assert!(asymmetric.scatter[0] < 1e-12);
    assert!(asymmetric.scatter[3] < 1e-12);
}

#[test]
fn torso_relative_scatter_has_its_own_twenty_sample_threshold_and_cap() {
    // Constant torso height and moving HMD give the inverse MAD pattern.
    let saved = coupled_height_samples(false, true);
    assert!(saved.scatter[0] < 1e-12);
    assert!((saved.scatter[3] - 0.02).abs() < 1e-12);
    assert_eq!(saved.limits(&params()), [0.03, 15.0, 30.0, 0.06]);
    let mut now = saved.clone();
    now.height_m += 0.05;
    now.scatter = [0.0; 4];
    assert!(saved.matches(&now, Part::Torso, &params()));
    assert!(!saved.matches(&now, Part::Left, &params()));
    let mut short = saved.clone();
    short.samples = 19;
    assert!(!short.matches(&now, Part::Torso, &params()));
    now.height_m = saved.height_m + 0.07;
    assert!(!saved.matches(&now, Part::Torso, &params()));
}

#[test]
fn startup_comparison_uses_saved_relative_height_scatter_and_count() {
    let mut watch = FitWatch::default();
    run(&mut watch, 0, 1100, |_, _, _| {});
    let mut saved = watch.signature(Part::Torso, &[]).unwrap();
    let update_context = |signature: &mut FitSignature| {
        let target = signature.target.clone();
        signature
            .context
            .iter_mut()
            .find(|(part, _)| *part == Part::Torso)
            .unwrap()
            .1 = target;
    };
    saved.target.height_m -= 0.05;
    saved.target.scatter[3] = 0.02;
    update_context(&mut saved);
    assert_eq!(saved.target.samples, 20);
    assert!(!watch.mismatches(&saved, Part::Torso, &params()));
    saved.target.samples = 19;
    update_context(&mut saved);
    assert!(watch.mismatches(&saved, Part::Torso, &params()));
    saved.target.samples = 20;
    saved.target.scatter[3] = 0.0;
    update_context(&mut saved);
    watch
        .parts
        .get_mut(&Part::Torso)
        .unwrap()
        .baseline
        .as_mut()
        .unwrap()
        .scatter[3] = 0.02;
    assert!(watch.mismatches(&saved, Part::Torso, &params()));
}

#[test]
fn fit_parameter_updates_validate_bounds_atomically_and_defaults_remain_off() {
    let mut p = Params::default();
    assert_eq!(
        (
            p.fit_watch,
            p.fit_height_m,
            p.fit_tilt_deg,
            p.fit_yaw_deg,
            p.fit_votes,
            p.fit_stand_deg,
            p.fit_gap_s,
            p.fit_keep_samples
        ),
        (0.0, 0.03, 15.0, 30.0, 5, 12.0, 5.0, 600.0)
    );
    for (name, value) in [
        ("fit_watch", "1"),
        ("fit_height_m", "0.01"),
        ("fit_tilt_deg", "1"),
        ("fit_yaw_deg", "1"),
        ("fit_votes", "1"),
        ("fit_stand_deg", "0"),
        ("fit_stand_deg", "45"),
        ("fit_gap_s", "1"),
        ("fit_keep_samples", "0"),
        ("fit_keep_samples", "18000"),
    ] {
        p.set(name, value).unwrap();
    }
    for (name, value) in [
        ("fit_watch", "0.5"),
        ("fit_height_m", "0"),
        ("fit_tilt_deg", "NaN"),
        ("fit_yaw_deg", "inf"),
        ("fit_votes", "0"),
        ("fit_votes", "1.5"),
        ("fit_stand_deg", "45.01"),
        ("fit_gap_s", "0.999"),
        ("fit_keep_samples", "18000.1"),
        ("fit_keep_samples", "NaN"),
    ] {
        let before = p.clone();
        assert!(p.set(name, value).is_err(), "{name}");
        assert_eq!(p, before);
    }
}

#[test]
fn hmd_and_each_tracker_must_be_stationary_and_all_three_nonstanding_postures_are_ignored() {
    for moving in [
        ReferenceId::Hmd,
        ReferenceId::Tracker(1),
        ReferenceId::Tracker(2),
        ReferenceId::Tracker(3),
    ] {
        for rotation in [false, true] {
            let mut watch = FitWatch::default();
            run(&mut watch, 0, 300, |tick, sample, refs| {
                let amount = if tick % 2 == 0 {
                    0.0
                } else if rotation {
                    3.1_f64.to_radians()
                } else {
                    0.021
                };
                if moving == ReferenceId::Tracker(1) {
                    if rotation {
                        sample.rotation = Quat::yaw(amount);
                    } else {
                        sample.position.x += amount;
                    }
                } else {
                    let pose = refs.get_mut(&moving).unwrap();
                    if rotation {
                        pose.rotation = Quat::yaw(amount);
                    } else {
                        pose.position.x += amount;
                    }
                }
            });
            assert_eq!(
                watch.status(Part::Torso).created,
                0,
                "{moving:?} rotation={rotation}"
            );
        }
    }
    for posture in ["floor", "lying", "shins_22"] {
        let mut watch = FitWatch::default();
        run(&mut watch, 0, 3000, |_, sample, refs| {
            sample.position = match posture {
                "lying" => Vec3::new(0.8, 0.2, 0.0),
                "floor" => Vec3::new(0.0, 0.4, 0.5),
                _ => Vec3::new(0.0, 0.65, 0.22),
            };
            refs.get_mut(&ReferenceId::Hmd).unwrap().position.y =
                if posture == "lying" { 0.3 } else { 1.1 };
        });
        assert_eq!(watch.status(Part::Torso).refits, 0, "{posture}");
        assert_eq!(watch.status(Part::Torso).created, 0, "{posture}");
    }
}

#[test]
fn stored_three_part_yaw_context_handles_2000_fits_face_turns_and_one_strap_rotation() {
    let mut seed = 0x92a1_b783_c456_d0efu64;
    let mut value = || {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 11) as f64 / ((1u64 << 53) as f64)
    };
    for _ in 0..2000 {
        let face = (value() * 90.0) - 45.0;
        let mut old = BTreeMap::new();
        for part in [Part::Torso, Part::Left, Part::Right] {
            let q = Quat::new(value() - 0.5, value() - 0.5, value() - 0.5, value() - 0.5)
                .normalized()
                .unwrap();
            old.insert(
                part,
                FitBaseline {
                    height_m: if part == Part::Torso { 1.0 } else { 0.1 },
                    hmd_height_m: 1.7,
                    up: q.conjugate().rotate(UP),
                    forward: q.conjugate().rotate(Vec3::new(0.0, 0.0, -1.0)),
                    scatter: [0.0; 4],
                    samples: 20,
                },
            );
        }
        for strap in [false, true] {
            let mut now = FitWatch::default();
            for (part, before) in &old {
                let mut baseline = before.clone();
                baseline.forward = turn(
                    baseline.forward,
                    baseline.up,
                    face - if strap && *part == Part::Left {
                        45.0
                    } else {
                        0.0
                    },
                );
                now.parts.insert(
                    *part,
                    One {
                        baseline: Some(baseline),
                        ..One::default()
                    },
                );
            }
            for part in [Part::Torso, Part::Left, Part::Right] {
                let signature = FitSignature {
                    target: old[&part].clone(),
                    references: Vec::new(),
                    context: old.iter().map(|(p, b)| (*p, b.clone())).collect(),
                };
                assert_eq!(
                    now.mismatches(&signature, part, &params()),
                    strap && part == Part::Left
                );
            }
            let signature = FitSignature {
                target: old[&Part::Right].clone(),
                references: vec![(Part::Left, old[&Part::Left].clone())],
                context: old.iter().map(|(p, b)| (*p, b.clone())).collect(),
            };
            assert_eq!(now.mismatches(&signature, Part::Right, &params()), strap);
        }
    }
}

#[test]
fn a_partial_baseline_creation_removes_face_yaw_using_the_surviving_parts() {
    let mut watch = FitWatch::default();
    run(&mut watch, 0, 500, |_, _, _| {});
    let old = watch.signature(Part::Left, &[]).unwrap();
    assert_eq!(old.context.len(), 3);
    watch.reset(Part::Left);
    run(&mut watch, 501, 800, |_, _, refs| {
        refs.get_mut(&ReferenceId::Hmd).unwrap().rotation = Quat::yaw(45_f64.to_radians())
    });
    assert_eq!(watch.status(Part::Left).created, 1);
    assert!(!watch.mismatches(&old, Part::Left, &params()));
    assert!(
        angle(
            old.target.forward,
            watch.parts[&Part::Left].baseline.as_ref().unwrap().forward
        ) < 1e-7
    );
}

#[test]
fn startup_comparison_uses_saved_side_mad_and_count_instead_of_current_side() {
    let mut watch = FitWatch::default();
    run(&mut watch, 0, 1100, |_, _, _| {});
    let mut signature = watch.signature(Part::Torso, &[]).unwrap();
    signature.target.height_m -= 0.05;
    signature.target.scatter[0] = 0.02;
    signature
        .context
        .iter_mut()
        .find(|(p, _)| *p == Part::Torso)
        .unwrap()
        .1 = signature.target.clone();
    assert!(!watch.mismatches(&signature, Part::Torso, &params()));
    signature.target.samples = 19;
    signature
        .context
        .iter_mut()
        .find(|(p, _)| *p == Part::Torso)
        .unwrap()
        .1 = signature.target.clone();
    assert!(watch.mismatches(&signature, Part::Torso, &params()));
    signature.target.samples = 20;
    signature.target.scatter[0] = 0.0;
    signature
        .context
        .iter_mut()
        .find(|(p, _)| *p == Part::Torso)
        .unwrap()
        .1 = signature.target.clone();
    watch
        .parts
        .get_mut(&Part::Torso)
        .unwrap()
        .baseline
        .as_mut()
        .unwrap()
        .scatter[0] = 0.02;
    assert!(watch.mismatches(&signature, Part::Torso, &params()));
}

#[test]
fn initial_and_high_candidates_require_mutually_comparable_hmd_heights() {
    let sample = |hmd_height_m| FitBaseline {
        height_m: 1.0,
        hmd_height_m,
        up: UP,
        forward: Vec3::new(0.0, 0.0, -1.0),
        scatter: [0.0; 4],
        samples: 5,
    };
    let mut initial = One::default();
    for i in 0..20 {
        assert!(
            initial
                .observe(
                    sample(if i % 2 == 0 { 1.5 } else { 1.7 }),
                    Part::Torso,
                    &params()
                )
                .is_none()
        );
    }
    assert!(initial.baseline.is_none());
    for _ in 0..3 {
        assert!(
            initial
                .observe(sample(1.7), Part::Torso, &params())
                .is_none()
        );
    }
    assert_eq!(
        initial.observe(sample(1.7), Part::Torso, &params()),
        Some(FitEventKind::Created)
    );
    let mut higher = One::default();
    for _ in 0..5 {
        higher.observe(sample(1.5), Part::Torso, &params());
    }
    assert!(higher.baseline.is_some());
    for i in 0..30 {
        assert!(
            higher
                .observe(
                    sample(if i % 2 == 0 { 1.7 } else { 1.9 }),
                    Part::Torso,
                    &params()
                )
                .is_none()
        );
    }
    assert_eq!(higher.status.rebuilt, 0);
    for _ in 0..8 {
        assert!(
            higher
                .observe(sample(1.9), Part::Torso, &params())
                .is_none()
        );
    }
    assert_eq!(
        higher.observe(sample(1.9), Part::Torso, &params()),
        Some(FitEventKind::Rebuilt)
    );
}

#[test]
fn normalized_component_medians_are_preserved_even_when_not_orthogonal() {
    // Five physical orientations within one degree of identity. Independent
    // Python scalar-median calculation gives the two expected unit vectors;
    // their dot product is 0.0001354399843, not zero.
    let rotations = [
        Quat::new(
            0.9999666674860572,
            0.000879700383906166,
            -0.005316662546017149,
            0.006133770735472348,
        ),
        Quat::new(
            0.9999839434439575,
            -0.004689262971225799,
            7.090403186802693e-5,
            0.0031809809300015913,
        ),
        Quat::new(
            0.9999975365514808,
            -0.0012684894241121276,
            0.0007606181939003562,
            0.0016550787032246438,
        ),
        Quat::new(
            0.9999675591289781,
            0.0028610641367497014,
            0.004944094506936203,
            -0.0056789903280118305,
        ),
        Quat::new(
            0.9999966245604509,
            0.0017902417770484969,
            0.0017221459616241742,
            0.0007616530516296617,
        ),
    ];
    let samples = rotations
        .into_iter()
        .map(|q| FitBaseline {
            height_m: 1.0,
            hmd_height_m: 1.7,
            up: q.rotate(UP),
            forward: q.rotate(Vec3::new(0.0, 0.0, -1.0)),
            scatter: [0.0; 4],
            samples: 1,
        })
        .collect();
    let baseline = aggregate(&samples);
    let up = Vec3::new(
        -0.003312268701676062,
        0.9999930792287675,
        0.0016942168149166495,
    );
    let forward = Vec3::new(
        -0.0015170962041983372,
        0.0018246396268941814,
        -0.9999971845507062,
    );
    assert!((baseline.up - up).norm() < 1e-12);
    assert!((baseline.forward - forward).norm() < 1e-12);
    assert!(baseline.up.dot(baseline.forward).abs() > 1e-4);
    assert!(baseline.valid());
    let mut turned = baseline.clone();
    turned.forward = turn(turned.forward, turned.up, 45.0);
    assert!((yaw(&baseline, &turned).abs() - 45.0).abs() < 1e-10);
    assert!(!baseline.matches(&turned, Part::Torso, &params()));
}
