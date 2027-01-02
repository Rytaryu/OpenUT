use super::*;
use openut_space::estimate::{
    Estimator, Part, PartPrior, Phase, PriorSnapshot, Reference, ReferenceId, SubsetPrior,
    TrackerSample,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

fn output(paths: &[&Path], extra: &[&str]) -> Vec<u8> {
    let args = paths
        .iter()
        .map(|path| path.as_os_str().to_owned())
        .chain(extra.iter().map(OsString::from));
    let mut bytes = Vec::new();
    let mut diagnostics = Vec::new();
    run_with_diagnostics(args, &mut bytes, &mut diagnostics).unwrap();
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    bytes
}

fn three_trackers(seconds: u64) -> Vec<Row> {
    let mut rows = vec![header(), space(0)];
    for i in 0..=seconds * 10 {
        let t = i * 100_000;
        let x = (i % 20) as f64 * 0.0005;
        let mut reference = vr(t, [x as f32, 1.75, 0.0], [1.0, 0.0, 0.0, 0.0]);
        if let Row::Vr(vr) = &mut reference {
            vr.dev[1].p = Some([(x + 0.25) as f32, 1.25, 0.0]);
        }
        rows.push(reference);
        for (index, p) in [
            [x as f32, 1.0, 0.0],
            [(x - 0.2) as f32, 0.2, 0.0],
            [(x + 0.2) as f32, 0.2, 0.0],
        ]
        .into_iter()
        .enumerate()
        {
            rows.push(pose(
                t,
                char::from(b'A' + index as u8),
                index as u8 + 1,
                p,
                [1.0, 0.0, 0.0, 0.0],
                2,
            ));
        }
    }
    rows
}

fn prior_options(paths: &[&Path], args: &[&str]) -> Options {
    parse_args(
        paths
            .iter()
            .map(|p| p.as_os_str().to_owned())
            .chain(args.iter().map(OsString::from)),
    )
    .unwrap()
    .unwrap()
}

fn short_prior_options(paths: &[&Path]) -> Options {
    // Lower qualification thresholds only in the synthetic tests: production
    // defaults require a much longer night and 600 samples for each subset.
    prior_options(
        paths,
        &[
            "--prior",
            "chain",
            "--set",
            "part_votes=2",
            "--set",
            "prior_min_samples=20",
            "--set",
            "ridge_ready_samples=1",
            "--set",
            "prior_check_samples=3",
            "--variant",
            "ridge=ridge,gate=turn",
        ],
    )
}

#[test]
fn without_prior_matches_actual_untouched_main_cli_bytes() {
    // Captured from the e81751c main CLI, before LE-19 changes. Fixtures use
    // identity rotations and deterministic arithmetic, without trigonometry.
    let flat = Fixture::new(&flat(45));
    let three = Fixture::new(&three_trackers(45));
    for (path, args, length, expected) in [
        (
            &flat.0,
            vec![],
            10_442,
            "a4eea952785a90d19f98b29aa1119c66273fe5fc84cc407b8e0e7ec652b623d8",
        ),
        (
            &flat.0,
            vec!["--json"],
            31_370,
            "c93c64f569b56e35923499be053fee692db62d795dd9fa4794e97af75fd03c7d",
        ),
        (
            &flat.0,
            vec![
                "--set",
                "fit_tau_s=300",
                "--set",
                "offset_tau_s=0",
                "--set",
                "runaway=true",
                "--json",
            ],
            31_444,
            "f11854a5e8c9df6fbbb635766178d00fb9092495f4b074ab24dba18947f9628d",
        ),
        (
            &three.0,
            vec![
                "--variant",
                "base=joint",
                "--variant",
                "ridge=ridge,gate=turn",
                "--json",
            ],
            111_041,
            "361fab57130b45e56869a8e523053fed41393d32e54ee9e323bac7ba4a3a52ec",
        ),
        (
            &three.0,
            vec![
                "--variant",
                "base=joint",
                "--variant",
                "ridge=ridge,gate=turn,turn_deg=10",
                "--intervals",
            ],
            5_520,
            "44a33f4b387ad6d0da71e0a41794087bdafd649e3f19f63ac818430edfaef5ba",
        ),
    ] {
        let mut bytes = Vec::new();
        let mut diagnostics = Vec::new();
        let input = std::iter::once(path.as_os_str().to_owned());
        run_legacy(
            input.chain(args.iter().map(OsString::from)),
            &mut bytes,
            &mut diagnostics,
        )
        .unwrap();
        assert!(diagnostics.is_empty());
        if args.contains(&"--intervals") {
            // LE-23 adds only this scalar to the old interval schema. Check its
            // value in every variant, remove exactly those new bytes, and keep
            // the entire original interval byte golden unchanged.
            let text = String::from_utf8(bytes).unwrap();
            let mut fields = 0;
            for line in text.lines() {
                let row: Value = serde_json::from_str(line).unwrap();
                for variant in row["variants"].as_object().unwrap().values() {
                    assert_eq!(variant["turn_deg"], 10.0);
                    fields += 1;
                }
            }
            let addition = ",\"turn_deg\":10.0";
            assert!(fields > 0);
            assert_eq!(text.matches(addition).count(), fields);
            // LE-24 adds three more, all empty because this body never turns.
            let swaps = ",\"switches\":0,\"model_swaps\":0,\"swap_cm\":null";
            assert_eq!(text.matches(swaps).count(), fields);
            bytes = text.replace(addition, "").replace(swaps, "").into_bytes();
        } else if args.contains(&"--variant") {
            // LE-24 adds two scalars to every row of the comparison table.
            let text = String::from_utf8(bytes).unwrap();
            let summary: Value = serde_json::from_str(&text).unwrap();
            let groups = summary["scenarios"][0]["groups"].as_array().unwrap().len();
            let swaps =
                "          \"repeated_swaps_fraction\": 0.0,\n          \"max_model_swaps\": 0,\n";
            assert!(groups > 0);
            assert_eq!(text.matches(swaps).count(), groups);
            bytes = text.replace(swaps, "").into_bytes();
        }
        let actual: String = Sha256::digest(&bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(bytes.len(), length, "{args:?}");
        assert_eq!(actual, expected, "{args:?}");
    }
}

fn source_parts(samples: u64) -> PriorSnapshot {
    PriorSnapshot {
        parts: [Part::Torso, Part::Left, Part::Right]
            .into_iter()
            .map(|part| PartPrior {
                part,
                samples,
                subsets: Vec::new(),
            })
            .collect(),
    }
}

#[test]
fn chain_skips_ineligible_middle_night_and_cyclic_wraps_to_last_night() {
    let first = source_parts(101);
    let third = source_parts(303);
    let recordings = [first.clone(), PriorSnapshot::default(), third.clone()];
    let chain = super::super::prior::inputs(&recordings, PriorMode::Chain, false);
    assert_eq!(chain, [PriorSnapshot::default(), first.clone(), first]);
    let cyclic = super::super::prior::inputs(&recordings, PriorMode::Cyclic, false);
    assert_eq!(cyclic[0], third);
    assert_eq!(cyclic[1], recordings[0]);
    assert_eq!(cyclic[2], recordings[0]);
    assert_eq!(
        super::super::prior::inputs(&[recordings[0].clone()], PriorMode::Cyclic, false),
        [PriorSnapshot::default()],
        "a night cannot use its own recording"
    );
}

#[test]
fn archive_chain_keeps_both_preceding_nights_and_excludes_the_current_night() {
    use super::super::{prior, replay};

    let first = Fixture::new(&three_trackers(26));
    let second = Fixture::new(&three_trackers(29));
    let third = Fixture::new(&three_trackers(32));
    let paths = [&*first.0, &*second.0, &*third.0];
    let options = prior_options(
        &paths,
        &[
            "--prior",
            "chain",
            "--set",
            "part_votes=2",
            "--set",
            "fit_gap_s=1",
            "--set",
            "prior_min_samples=20",
            "--set",
            "ridge_ready_samples=1",
            // A runtime age of 86 ms must not expire evaluation nights.
            "--set",
            "prior_max_age_days=0.000001",
            "--variant",
            "archive=ridge,fit_watch=1,prior_form=2",
        ],
    );
    let variant = &options.variants[0];
    let count = |input: &prior::Input| {
        let prior::Input::Archive(archive) = input else {
            panic!("wrong previous-night prior form");
        };
        assert!(
            archive.groups.len() <= 1,
            "the three fixtures have the same fit"
        );
        archive.groups.first().map_or(0, |group| {
            group.prior.bins[3]
                .parts
                .iter()
                .find(|part| part.part == Part::Torso)
                .unwrap()
                .samples
        })
    };
    let samples = |path: &Path| {
        let fitted = replay::record_binned_prior(path, &options, variant).unwrap();
        assert_eq!(fitted.len(), 1);
        fitted[0].bins[3]
            .parts
            .iter()
            .find(|part| part.part == Part::Torso)
            .unwrap()
            .samples
    };
    let n1 = samples(paths[0]);
    let n2 = samples(paths[1]);
    assert!(n1 > 0 && n2 > 0 && n1 + n2 < variant.params.prior_bin_cap);
    let nights = prior::nights(&options, &options.variants).unwrap();
    let chain: Vec<_> = nights[0].as_ref().unwrap().iter().map(count).collect();
    assert_eq!(chain, [0, n1, n1 + n2]);

    let mut cyclic = options.clone();
    cyclic.prior = Some(PriorMode::Cyclic);
    let nights = prior::nights(&cyclic, &cyclic.variants).unwrap();
    assert_eq!(
        nights[0]
            .as_ref()
            .unwrap()
            .iter()
            .map(count)
            .collect::<Vec<_>>(),
        [samples(paths[2]), n1, n1 + n2]
    );
}

fn archive_recording(
    torso_height: f64,
    parts: &[(Part, f64)],
) -> Vec<openut_space::estimate::BinnedPrior> {
    use openut_space::Vec3;
    use openut_space::estimate::{BinnedPrior, FitBaseline};

    let mut bins: [PriorSnapshot; 4] = Default::default();
    bins[3].parts = parts
        .iter()
        .map(|&(part, marker)| PartPrior {
            part,
            samples: 18_000,
            subsets: vec![SubsetPrior {
                fit: None,
                references: vec![],
                hip: false,
                samples: 18_000,
                gram: vec![0.0; 210],
                rhs: vec![[marker, 0.0, 0.0]; 20],
                min: vec![0.0; 20],
                max: vec![1.0; 20],
            }],
        })
        .collect();
    vec![BinnedPrior {
        fit: [torso_height, 0.2, 0.2].map(|height_m| FitBaseline {
            height_m,
            hmd_height_m: 1.7,
            up: Vec3::new(0.0, 1.0, 0.0),
            forward: Vec3::new(0.0, 0.0, -1.0),
            scatter: [0.0; 4],
            samples: 20,
        }),
        bins,
    }]
}

#[test]
fn archive_cyclic_fills_only_parts_missing_from_the_past() {
    use super::super::prior;
    use openut_space::estimate::Params;

    let mut recordings = [
        archive_recording(1.0, &[(Part::Torso, 1.0)]),
        archive_recording(1.0, &[(Part::Torso, 2.0)]),
        archive_recording(1.0, &[(Part::Left, 3.0)]),
    ];
    let params = Params::default();
    let chain = prior::archive_inputs(&recordings, PriorMode::Chain, false, &params).unwrap();
    let cyclic = prior::archive_inputs(&recordings, PriorMode::Cyclic, false, &params).unwrap();
    let existing = &chain[1].groups[0];
    let supplemented = &cyclic[1].groups[0];
    let parts = &supplemented.prior.bins[3].parts;

    assert!(chain[0].groups.is_empty());
    assert_eq!(chain[1].groups.len(), 1);
    assert_eq!(existing.prior.bins[3].parts.len(), 1);
    assert_eq!(cyclic[1].groups.len(), 1);
    assert_eq!(
        parts.iter().map(|part| part.part).collect::<Vec<_>>(),
        [Part::Torso, Part::Left]
    );
    assert_eq!(parts[0], existing.prior.bins[3].parts[0]);
    assert_eq!(parts[0].subsets[0].rhs[0][0], 1.0);
    assert_eq!(parts[1].subsets[0].rhs[0][0], 3.0);
    assert_eq!(supplemented.prior.fit, existing.prior.fit);
    assert_eq!(supplemented.last_used, existing.last_used);

    // With no previous night the left foot and torso come from separate
    // future nights, the newest available night for each part.
    let first = &cyclic[0].groups[0].prior.bins[3].parts;
    assert_eq!(first[0].subsets[0].rhs[0][0], 2.0);
    assert_eq!(first[1].subsets[0].rhs[0][0], 3.0);
    assert_eq!(
        cyclic[2], chain[2],
        "do not reuse a future input as historical data"
    );
    assert_eq!(
        chain[2].groups[0].prior.bins[3].parts[0].subsets[0].rhs[0][0],
        1.5
    );

    // Even when the future source also records the torso, its average
    // must not leak into the already available historical statistics.
    recordings[2] = archive_recording(1.02, &[(Part::Torso, 9.0), (Part::Left, 3.0)]);
    let overlapping =
        prior::archive_inputs(&recordings, PriorMode::Cyclic, false, &params).unwrap();
    assert_eq!(overlapping[1], cyclic[1]);
}

#[test]
fn archive_cyclic_keeps_different_fits_separate_and_never_evicts_a_past_group() {
    use super::super::prior;
    use openut_space::estimate::Params;

    let recordings = [
        archive_recording(0.5, &[(Part::Torso, 1.0)]),
        archive_recording(0.8, &[(Part::Torso, 2.0)]),
        archive_recording(1.1, &[(Part::Torso, 3.0)]),
        Vec::new(),
        archive_recording(1.4, &[(Part::Left, 4.0)]),
    ];
    let params = Params::default();
    let chain = prior::archive_inputs(&recordings, PriorMode::Chain, false, &params).unwrap();
    let cyclic = prior::archive_inputs(&recordings, PriorMode::Cyclic, false, &params).unwrap();

    assert_eq!(cyclic[1].groups.len(), 2);
    assert_eq!(cyclic[1].groups[0].prior.fit, recordings[4][0].fit);
    assert_eq!(cyclic[1].groups[0].prior.bins[3].parts[0].part, Part::Left);
    assert_eq!(cyclic[1].groups[1], chain[1].groups[0]);
    assert_eq!(chain[3].groups.len(), 3);
    assert_eq!(
        cyclic[3], chain[3],
        "no slot for the incompatible future fit"
    );
}

#[test]
fn archive_cyclic_does_not_wrap_a_part_that_was_recorded_before_eviction() {
    use super::super::prior;
    use openut_space::estimate::Params;

    let recordings = [
        archive_recording(0.3, &[(Part::Left, 1.0)]),
        archive_recording(0.6, &[(Part::Torso, 2.0)]),
        archive_recording(0.9, &[(Part::Torso, 3.0)]),
        archive_recording(1.2, &[(Part::Torso, 4.0)]),
        Vec::new(),
        archive_recording(1.2, &[(Part::Left, 5.0)]),
    ];
    let params = Params::default();
    let chain = prior::archive_inputs(&recordings, PriorMode::Chain, false, &params).unwrap();
    let cyclic = prior::archive_inputs(&recordings, PriorMode::Cyclic, false, &params).unwrap();
    assert_eq!(chain[4].groups.len(), 3);
    assert!(chain[4].groups.iter().all(|group| {
        group.prior.bins[3]
            .parts
            .iter()
            .all(|part| part.part != Part::Left)
    }));
    assert_eq!(cyclic[4], chain[4]);
}

#[test]
fn swapping_prior_exchanges_foot_statistics_without_touching_torso() {
    let mut first = source_parts(10);
    first.parts[1].samples = 20;
    first.parts[2].samples = 30;
    let result =
        super::super::prior::inputs(&[first, PriorSnapshot::default()], PriorMode::Chain, true);
    let values: Vec<_> = result[1]
        .parts
        .iter()
        .map(|part| (part.part, part.samples))
        .collect();
    assert_eq!(
        values,
        [(Part::Torso, 10), (Part::Left, 30), (Part::Right, 20)]
    );
}

fn vector(position: [f32; 3]) -> Vec3 {
    let [x, y, z] = position.map(f64::from);
    Vec3::new(x, y, z)
}

fn component_snapshot(rows: &[Row], variant: &Variant) -> PriorSnapshot {
    let mut params = variant.params.clone();
    params.prior = 0.0;
    let mut estimator = Estimator::new(params).unwrap();
    estimator.set_method(variant.method);
    estimator.set_gate(variant.gate);
    estimator.set_runaway(variant.runaway);
    estimator.set_calibrated(true, 0);
    let mut references = BTreeMap::new();
    for row in rows {
        match row {
            Row::Vr(vr) => {
                for device in &vr.dev {
                    let id = match device.c {
                        mr::DeviceClass::Hmd => ReferenceId::Hmd,
                        mr::DeviceClass::Controller => ReferenceId::Left,
                        mr::DeviceClass::Tracker => unreachable!(),
                    };
                    references.insert(
                        id,
                        Reference {
                            id,
                            at_us: vr.t,
                            position: vector(device.p.unwrap()),
                            rotation: Quat::IDENTITY,
                            valid: true,
                            worn: None,
                        },
                    );
                }
            }
            Row::Pose(pose) => {
                let dev = u32::from(pose.dev.unwrap());
                let sample = TrackerSample {
                    dev,
                    at_us: pose.t,
                    status: pose.st,
                    position: vector(pose.p.unwrap()),
                    rotation: Quat::IDENTITY,
                    velocity: Vec3::ZERO,
                    state: 0,
                };
                let output =
                    estimator.step(sample, &references.values().copied().collect::<Vec<_>>());
                let id = ReferenceId::Tracker(dev);
                references.insert(
                    id,
                    Reference {
                        id,
                        at_us: pose.t,
                        position: output.position,
                        rotation: output.rotation,
                        valid: output.phase == Phase::Tracking && output.state == 0,
                        worn: None,
                    },
                );
            }
            _ => {}
        }
    }
    estimator.prior_snapshot()
}

#[test]
fn generated_recording_is_actual_final_component_snapshot_with_prior_disabled() {
    let first_rows = three_trackers(8);
    let middle_rows = three_trackers(1);
    let last_rows = three_trackers(9);
    let first = Fixture::new(&first_rows);
    let middle = Fixture::new(&middle_rows);
    let last = Fixture::new(&last_rows);
    let options = short_prior_options(&[&first.0, &middle.0, &last.0]);
    let variant = &options.variants[0];
    let expected = [
        component_snapshot(&first_rows, variant),
        component_snapshot(&middle_rows, variant),
        component_snapshot(&last_rows, variant),
    ];
    assert_eq!(expected[0].parts.len(), 3, "the first night must qualify");
    assert!(
        expected[1].parts.is_empty(),
        "the middle night must not qualify"
    );
    assert_eq!(expected[2].parts.len(), 3, "the last night must qualify");
    assert_ne!(
        expected[0], expected[2],
        "different nights must be distinguishable"
    );
    assert_eq!(
        super::super::replay::record_prior(&first.0, &options, variant).unwrap(),
        expected[0]
    );
    let recordings = super::super::prior::recordings(&options, variant).unwrap();
    assert_eq!(recordings, expected);
    let chain = super::super::prior::inputs(&recordings, PriorMode::Chain, false);
    assert_eq!(
        chain,
        [
            PriorSnapshot::default(),
            expected[0].clone(),
            expected[0].clone()
        ]
    );
    let cyclic = super::super::prior::inputs(&recordings, PriorMode::Cyclic, false);
    assert_eq!(
        cyclic,
        [
            expected[2].clone(),
            expected[0].clone(),
            expected[0].clone()
        ]
    );
}

fn json(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap()
}

#[test]
fn prior_arguments_reject_invalid_combinations_without_echoing_private_values() {
    for args in [
        vec!["private-path", "--prior"],
        vec!["private-path", "--prior", "private-mode"],
        vec!["private-path", "--prior", "chain", "--prior", "cyclic"],
        vec!["private-path", "--prior-swap"],
        vec![
            "private-path",
            "--prior",
            "chain",
            "--prior-swap",
            "--prior-swap",
        ],
    ] {
        let error = parse_args(args.into_iter().map(OsString::from)).unwrap_err();
        assert!(!error.contains("private-path"));
        assert!(!error.contains("private-mode"));
    }
    for mode in ["chain", "cyclic"] {
        let options = prior_options(
            &[Path::new("synthetic")],
            &["--prior", mode, "--prior-swap"],
        );
        assert!(options.prior.is_some());
        assert!(options.prior_swap);
    }
}

#[test]
fn output_reports_per_night_parts_and_prior_rejection_without_coordinates() {
    let mut rows = three_trackers(8);
    // A distinctive synthetic absolute coordinate must never reach a report.
    for row in &mut rows {
        match row {
            Row::Vr(vr) => {
                for dev in &mut vr.dev {
                    dev.p.as_mut().unwrap()[2] = 1.234567;
                }
            }
            Row::Pose(pose) => pose.p.as_mut().unwrap()[2] = 1.234567,
            _ => {}
        }
    }
    let first = Fixture::new(&rows);
    let second = Fixture::new(&rows);
    let paths = [first.0.as_path(), second.0.as_path()];
    let args = [
        "--prior",
        "chain",
        // Exercise the prior check that reports used/rejected immediately
        // after prior_check_samples, before the new early-use watch ends.
        "--set",
        "prior_early=0",
        "--set",
        "part_votes=2",
        "--set",
        "prior_min_samples=20",
        "--set",
        "ridge_ready_samples=1",
        "--set",
        "prior_check_samples=3",
        "--variant",
        "p=ridge,gate=turn",
        "--variant",
        "np=ridge,gate=turn,prior=0",
    ];
    for format in [None, Some("--json")] {
        let mut args = args.to_vec();
        args.extend(format);
        let one = output(&paths, &args);
        assert_eq!(one, output(&paths, &args));
        let text = std::str::from_utf8(&one).unwrap();
        assert!(!text.contains("1.234567"));
        if format.is_some() {
            let report = json(&one);
            let parts = report["scenarios"][0]["parts"].as_array().unwrap();
            assert_eq!(parts.len(), 4);
            for row in parts {
                assert_eq!(row["changes"], 0);
                let epoch = &row["epochs"][0];
                assert_eq!(epoch["reset_s"], 0.0);
                assert_eq!(epoch["reason"], Value::Null);
                for field in ["torso_s", "left_s", "right_s"] {
                    assert!(epoch[field].as_f64().is_some_and(|s| s > 0.0 && s < 8.0));
                }
                let trackers = row["trackers"].as_array().unwrap();
                assert_eq!(trackers.len(), 3);
                for (tracker, part) in trackers.iter().zip(["torso", "left", "right"]) {
                    assert_eq!(tracker["part"], part);
                    assert_eq!(tracker["r_p_cm"], Value::Null);
                    let expected = if row["night"] == 2 && row["variant"] == "p" {
                        "used"
                    } else {
                        "absent"
                    };
                    assert_eq!(tracker["state"], expected, "{row}");
                }
            }
        } else {
            for expected in ["部位が決まるまで（秒）:", "学習記録:", "使った", "記録なし"]
            {
                assert!(text.contains(expected), "missing {expected}");
            }
        }
    }
    let mut swapped = args.to_vec();
    swapped.extend(["--prior-swap", "--json"]);
    let swapped = json(&output(&paths, &swapped));
    let second = swapped["scenarios"][0]["parts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["night"] == 2 && row["variant"] == "p")
        .unwrap();
    let trackers = second["trackers"].as_array().unwrap();
    assert_eq!(trackers[0]["state"], "used");
    for foot in &trackers[1..] {
        assert_eq!(foot["state"], "rejected");
        assert!(foot["r_p_cm"].as_f64().unwrap() > 10.0);
    }
}

#[test]
fn prior_disabled_variant_preserves_all_interval_values() {
    let first = Fixture::new(&three_trackers(45));
    let second = Fixture::new(&three_trackers(45));
    let paths = [first.0.as_path(), second.0.as_path()];
    let args = [
        "--set",
        "prior_min_samples=20",
        "--set",
        "part_votes=2",
        "--variant",
        "np=ridge,gate=turn,prior=0",
        "--intervals",
    ];
    let parse_lines = |bytes: Vec<u8>| {
        std::str::from_utf8(&bytes)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>()
    };
    let plain = parse_lines(output(&paths, &args));
    let mut with_prior = args.to_vec();
    with_prior.extend(["--prior", "chain"]);
    let mut enabled = parse_lines(output(&paths, &with_prior));
    assert!(!plain.is_empty());
    for row in &mut enabled {
        let expected = match row["tracker"].as_str().unwrap() {
            "A / 1" => "torso",
            "B / 2" => "left",
            "C / 3" => "right",
            other => panic!("unexpected synthetic tracker {other}"),
        };
        let expected = Value::from(expected);
        let variant = row["variants"]["np"].as_object_mut().unwrap();
        assert_eq!(variant.remove("part"), Some(expected));
        assert_eq!(variant.remove("prior"), Some(Value::Bool(false)));
        assert_eq!(variant.remove("hip"), Some(Value::Bool(false)));
    }
    assert_eq!(enabled, plain);
}

#[test]
fn turn_intervals_report_selected_prior_and_hip_and_reset_for_the_next_interval() {
    let mut rows = three_trackers(65);
    for row in &mut rows {
        if let Row::Pose(pose) = row
            && pose.dev != Some(1)
            && (30_100_000..40_000_000).contains(&pose.t)
        {
            let rotation = Quat::yaw(15_f64.to_radians());
            pose.q = Some([rotation.w, rotation.x, rotation.y, rotation.z].map(|v| v as f32));
        }
    }
    let first = Fixture::new(&rows);
    let second = Fixture::new(&rows);
    let bytes = output(
        &[&first.0, &second.0],
        &[
            "--prior",
            "chain",
            "--set",
            "part_votes=2",
            "--set",
            "prior_min_samples=20",
            "--set",
            "ridge_ready_samples=1",
            "--set",
            "ridge_solve_s=10",
            "--set",
            "prior_check_samples=3",
            "--set",
            "ridge_range_margin=10",
            "--set",
            "turn_select=0",
            "--set",
            "turn_ood=0",
            "--variant",
            "joint=joint",
            "--variant",
            "ridge=ridge,gate=turn",
            "--variant",
            "ridge_np=ridge,gate=turn,prior=0",
            "--intervals",
        ],
    );
    let intervals: Vec<Value> = std::str::from_utf8(&bytes)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let mut with_prior = 0;
    let mut without_prior = 0;
    let mut later_held = 0;
    for row in intervals {
        let variants = &row["variants"];
        assert_eq!(variants["joint"]["prior"], false);
        assert_eq!(variants["joint"]["hip"], false);
        assert_eq!(variants["ridge_np"]["prior"], false);
        let ridge = &variants["ridge"];
        if ridge["used"] == "ridge" {
            assert_eq!(ridge["ridge"], true);
            assert_eq!(ridge["hip"], true, "{row}");
            assert_eq!(variants["ridge_np"]["hip"], true, "{row}");
            if row["night"] == 2 {
                assert_eq!(ridge["prior"], true, "{row}");
                with_prior += 1;
            } else {
                assert_eq!(ridge["prior"], false, "{row}");
                without_prior += 1;
            }
        } else {
            assert_eq!(ridge["prior"], false);
            assert_eq!(ridge["hip"], false);
            if row["night"] == 2 && row["start_s"] == 60.0 {
                later_held += 1;
            }
        }
    }
    assert!(with_prior > 0, "night two must actually select the prior");
    assert!(
        without_prior > 0,
        "night one must select hip without a prior"
    );
    assert!(
        later_held > 0,
        "a later held interval must reset both flags"
    );
}

#[test]
fn undecided_parts_report_distinct_tracker_count_and_vote_reasons() {
    let one = Fixture::new(&flat(3));
    let three = Fixture::new(&three_trackers(3));
    let args = ["--prior", "chain", "--variant", "ridge=ridge", "--json"];
    for (fixture, reason) in [(&one, "tracker_count"), (&three, "votes")] {
        let report = json(&output(&[&fixture.0], &args));
        let row = &report["scenarios"][0]["parts"][0];
        assert_eq!(row["epochs"][0]["reason"], reason);
        for field in ["torso_s", "left_s", "right_s"] {
            assert_eq!(row["epochs"][0][field], Value::Null);
        }
        for tracker in row["trackers"].as_array().unwrap() {
            assert_eq!(tracker["part"], Value::Null);
            assert_eq!(tracker["state"], "absent");
        }
    }
}

#[test]
fn swapping_feet_reorders_both_gram_axes_and_every_feature_vector() {
    let d = 44;
    let original = SubsetPrior {
        fit: None,
        references: vec![Part::Left, Part::Right],
        hip: false,
        samples: 100,
        gram: (0..d)
            .flat_map(|i| (0..=i).map(move |j| (100 * i + j) as f64))
            .collect(),
        rhs: (0..d)
            .map(|i| [i as f64, i as f64 + 0.25, i as f64 + 0.5])
            .collect(),
        min: (0..d).map(|i| i as f64).collect(),
        max: (0..d).map(|i| i as f64 + 1.0).collect(),
    };
    let snapshot = PriorSnapshot {
        parts: vec![PartPrior {
            part: Part::Torso,
            samples: 100,
            subsets: vec![original.clone()],
        }],
    };
    snapshot.validate().unwrap();
    let selected = super::super::prior::inputs(
        &[snapshot, PriorSnapshot::default()],
        PriorMode::Chain,
        true,
    );
    selected[1].validate().unwrap();
    let actual = &selected[1].parts[0].subsets[0];
    let indices: Vec<_> = (0..20).chain(32..44).chain(20..32).collect();
    assert_eq!(actual.references, [Part::Left, Part::Right]);
    for (i, &old_i) in indices.iter().enumerate() {
        assert_eq!(actual.rhs[i], original.rhs[old_i]);
        assert_eq!(actual.min[i], original.min[old_i]);
        assert_eq!(actual.max[i], original.max[old_i]);
        for (j, &old_j) in indices[..=i].iter().enumerate() {
            let old_index = old_i.max(old_j) * (old_i.max(old_j) + 1) / 2 + old_i.min(old_j);
            assert_eq!(actual.gram[i * (i + 1) / 2 + j], original.gram[old_index]);
        }
    }
}

#[test]
fn each_part_uses_its_latest_eligible_other_night() {
    let older = source_parts(101);
    let newer = PriorSnapshot {
        parts: vec![PartPrior {
            part: Part::Right,
            samples: 202,
            subsets: Vec::new(),
        }],
    };
    let recordings = [older.clone(), newer.clone(), PriorSnapshot::default()];
    let chain = super::super::prior::inputs(&recordings, PriorMode::Chain, false);
    let mut expected = older;
    expected.parts[2] = newer.parts[0].clone();
    assert_eq!(chain[2], expected);
    let cyclic = super::super::prior::inputs(&recordings, PriorMode::Cyclic, false);
    assert_eq!(
        cyclic[0], newer,
        "the first night must not use its own parts"
    );
}

#[test]
fn intervals_report_the_pinned_body_angle_and_count_a_seven_degree_turn() {
    let mut rows = three_trackers(75);
    for row in &mut rows {
        if let Row::Pose(pose) = row
            && pose.dev == Some(1)
            && pose.t >= 65_000_000
        {
            let q = Quat::yaw(7_f64.to_radians());
            pose.q = Some([q.w as f32, q.x as f32, q.y as f32, q.z as f32]);
        }
    }
    let fixture = Fixture::new(&rows);
    let bytes = output(
        &[&fixture.0],
        &[
            "--intervals",
            "--set",
            "settle_s=0",
            "--set",
            "ready_samples=1",
            "--set",
            "ready_pairs=1",
            "--set",
            "ridge_ready_samples=1",
            "--set",
            "ridge_solve_s=1",
            "--set",
            "ridge_range_margin=10",
            "--set",
            "part_votes=2",
            "--variant",
            "body=ridge,gate=turn",
            "--variant",
            "old=ridge,gate=turn,turn_deg=10",
            "--variant",
            "score=ridge,gate=score",
        ],
    );
    let rows: Vec<Value> = String::from_utf8(bytes)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let row = rows
        .iter()
        .find(|row| row["tracker"] == "A / 1" && row["start_s"] == 60.0 && row["length_s"] == 10.0)
        .expect("the synthetic body has a complete interval containing its seven-degree turn");
    assert_eq!(row["variants"]["body"]["turn_deg"], 5.0);
    assert_eq!(row["variants"]["body"]["turn_s"], 5.0);
    assert_eq!(row["variants"]["old"]["turn_deg"], 10.0);
    assert!(row["variants"]["old"]["turn_s"].is_null());
    assert_eq!(row["variants"]["score"]["turn_deg"], 5.0);
    assert_eq!(row["variants"]["score"]["turn_s"], 5.0);
    for key in ["position", "rotation", "p", "q"] {
        assert!(row.get(key).is_none());
    }
}
