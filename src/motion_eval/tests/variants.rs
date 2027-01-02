use super::*;
use serde_json::Value;
use sha2::{Digest, Sha256};

fn output(paths: &[&Path], extra: &[&str]) -> Vec<u8> {
    let args = paths
        .iter()
        .map(|path| path.as_os_str().to_owned())
        .chain(extra.iter().map(OsString::from));
    let mut out = Vec::new();
    let mut diagnostics = Vec::new();
    run_with_diagnostics(args, &mut out, &mut diagnostics).unwrap();
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    out
}

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn without_zero_learning_guard_counters(bytes: &[u8], json: bool) -> Vec<u8> {
    let text = std::str::from_utf8(bytes).unwrap();
    let lines: Vec<_> = text.split_inclusive('\n').collect();
    let mut output = String::new();
    let mut removed = 0;
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        if json && line.trim_start() == "\"learning_guard\": {\n" {
            let indent = line.strip_suffix("\"learning_guard\": {\n").unwrap();
            let expected = format!(
                "{indent}\"learning_guard\": {{\n{indent}  \"hmd\": 0,\n{indent}  \"jump\": 0,\n{indent}  \"starts\": 0,\n{indent}  \"samples\": 0\n{indent}}},\n"
            );
            assert_eq!(lines[index..index + 6].concat(), expected);
            index += 6;
            removed += 1;
            continue;
        }
        if !json && line.starts_with("走り出した姿勢の除外:") {
            assert_eq!(
                line,
                "走り出した姿勢の除外: HMDからの距離による検知=0 姿勢 急な移動による検知=0 姿勢 期間開始=0 回 学習から外した見本=0 件\n"
            );
            removed += 1;
        } else {
            output.push_str(line);
        }
        index += 1;
    }
    assert_eq!(removed, 2, "one tracker and its combined row");
    output.into_bytes()
}

#[test]
fn legacy_tables_match_pre_le11_bytes_with_new_guard_counters_separated() {
    // Captured by the 43d99b3 main binary before LE-11 changes, using the
    // original flat(45) fixture. No platform-dependent trigonometry is involved.
    let fixture = Fixture::new(&flat(45));
    for (args, length, hash) in [
        (
            vec![],
            10_112,
            "82f555c0b544dcb375c137d84bdbf86094ae32a126e7dd381eb7c8b58be07189",
        ),
        (
            vec!["--json"],
            31_154,
            "bfa6129d0b0bf5a3777b80670355804ce44a227785432d21a49ca4141cea18bd",
        ),
        (
            vec![
                "--set",
                "fit_tau_s=300",
                "--set",
                "offset_tau_s=0",
                "--set",
                "runaway=true",
                "--json",
            ],
            31_228,
            "9e70aef5bfb831a19a14ee524a6da0ef40912f0cd6af473cfe70986137aa8c09",
        ),
    ] {
        let mut bytes = Vec::new();
        let mut diagnostics = Vec::new();
        let input = std::iter::once(fixture.0.as_os_str().to_owned());
        run_legacy(
            input.chain(args.iter().map(OsString::from)),
            &mut bytes,
            &mut diagnostics,
        )
        .unwrap();
        assert!(diagnostics.is_empty());
        // LE-16 adds only the explicitly verified zero-valued counter block
        // for this unchanged, detection-free historical recording.
        let actual = without_zero_learning_guard_counters(&bytes, args.contains(&"--json"));
        assert_eq!(actual.len(), length);
        assert_eq!(digest(&actual), hash);
    }
}

fn private_rows(seconds: u64) -> Vec<Row> {
    let mut rows = flat(seconds);
    let mut extra = Vec::new();
    for row in &mut rows {
        match row {
            Row::Vr(vr) => {
                vr.dev[0].p = Some([1.234567, 1.75, -7.654321]);
                vr.dev[1].p = Some([1.234567, 1.25, -7.654321]);
            }
            Row::Pose(p) => {
                p.p = Some([1.234567, 1.0, -7.654321]);
                extra.push(pose(
                    p.t,
                    'B',
                    2,
                    [1.734567, 0.75, -7.654321],
                    [1.0, 0.0, 0.0, 0.0],
                    2,
                ));
            }
            _ => {}
        }
    }
    rows.extend(extra);
    rows.sort_by_key(|row| row.t().unwrap_or(0));
    rows
}

fn json_lines(bytes: &[u8]) -> Vec<Value> {
    std::str::from_utf8(bytes)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn interval_rows_pair_the_same_windows_and_never_disclose_recorded_coordinates() {
    let fixture = Fixture::new(&private_rows(45));
    let args = [
        "--variant",
        "base=joint",
        "--variant",
        "same=joint,gate=score",
        "--variant",
        "ridge=ridge,gate=turn",
        "--intervals",
    ];
    let one = output(&[&fixture.0], &args);
    assert_eq!(one, output(&[&fixture.0], &args));
    let text = std::str::from_utf8(&one).unwrap();
    for private in [
        "1.234567",
        "-7.654321",
        "1.734567",
        "position",
        "rotation",
        "session",
        "started_wall_ms",
    ] {
        assert!(!text.contains(private), "output discloses {private}");
    }
    let rows = json_lines(&one);
    assert!(!rows.is_empty());
    for row in &rows {
        for key in [
            "night",
            "tracker",
            "length_s",
            "start_s",
            "learn_min",
            "motion",
            "together",
            "hold",
            "variants",
        ] {
            assert!(row.get(key).is_some(), "missing {key}: {row}");
        }
        assert_eq!(row["night"], 1);
        assert_eq!(row["together"], false);
        assert_eq!(row["motion"], "still");
        assert_eq!(row["variants"].as_object().unwrap().len(), 3);
        for value in row["variants"].as_object().unwrap().values() {
            for key in [
                "model",
                "used",
                "refs",
                "reason",
                "score_cm",
                "mean_cm",
                "end_cm",
                "max_cm",
                "clamped",
                "switched",
                "fixing",
                "turn_s",
                "switches",
                "model_swaps",
                "swap_cm",
                "ood_s",
                "guard",
            ] {
                assert!(value.get(key).is_some(), "missing {key}: {value}");
            }
        }
        assert_eq!(row["variants"]["base"], row["variants"]["same"]);
    }
    let mut together_args = args.to_vec();
    together_args.push("--together");
    let together = json_lines(&output(&[&fixture.0], &together_args));
    let key = |row: &Value| {
        (
            row["night"].clone(),
            row["tracker"].clone(),
            row["length_s"].clone(),
            row["start_s"].clone(),
        )
    };
    let ordinary: Vec<_> = together
        .iter()
        .filter(|row| row["together"] == false)
        .collect();
    let masked: Vec<_> = together
        .iter()
        .filter(|row| row["together"] == true)
        .collect();
    assert_eq!(
        ordinary.iter().map(|row| key(row)).collect::<Vec<_>>(),
        rows.iter().map(&key).collect::<Vec<_>>()
    );
    assert_eq!(
        masked.iter().map(|row| key(row)).collect::<Vec<_>>(),
        rows.iter().map(key).collect::<Vec<_>>()
    );
}

fn moving_rows(seconds: u64) -> Vec<Row> {
    let mut rows = vec![header(), space(0)];
    let mut held = [0.0; 3];
    for i in 0..=seconds * 10 {
        let at = i * 100_000;
        let t = i as f64 * 0.1;
        let (tracker, torso, hmd, head) = body(t);
        rows.push(vr(at, p32(hmd), q32(head)));
        let lost = (120_000_000..122_000_000).contains(&at);
        if !lost {
            held = p32(tracker);
        }
        rows.push(pose(at, 'A', 1, held, q32(torso), if lost { 4 } else { 2 }));
    }
    rows
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(f64::total_cmp);
    if values.len().is_multiple_of(2) {
        values[values.len() / 2 - 1] * 0.5 + values[values.len() / 2] * 0.5
    } else {
        values[values.len() / 2]
    }
}

#[test]
fn paired_summary_matches_interval_arithmetic_and_reports_actual_tracking_per_variant() {
    let fixture = Fixture::new(&moving_rows(145));
    let args = [
        "--variant",
        "base=joint",
        "--variant",
        "other=joint,gate=turn",
    ];
    let mut interval_args = args.to_vec();
    interval_args.push("--intervals");
    let intervals = json_lines(&output(&[&fixture.0], &interval_args));
    let mut summary_args = args.to_vec();
    summary_args.push("--json");
    let bytes = output(&[&fixture.0], &summary_args);
    assert_eq!(bytes, output(&[&fixture.0], &summary_args));
    let summary: Value = serde_json::from_slice(&bytes).unwrap();
    let scenario = &summary["scenarios"][0];
    let pairs: Vec<_> = scenario["paired"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|pair| pair["night"].is_null() && pair["tracker"] == "all")
        .collect();
    assert!(!pairs.is_empty());
    for pair in pairs {
        if pair["night"].is_null() && pair["tracker"] == "all" {
            let length = pair["length_s"].as_f64().unwrap();
            let mut deltas: Vec<_> = intervals
                .iter()
                .filter(|row| row["length_s"].as_f64() == Some(length))
                .map(|row| {
                    row["variants"]["other"]["mean_cm"].as_f64().unwrap()
                        - row["variants"]["base"]["mean_cm"].as_f64().unwrap()
                })
                .collect();
            assert_eq!(pair["intervals"].as_u64(), Some(deltas.len() as u64));
            if !deltas.is_empty() {
                // Interval distances have one decimal place; allow only their
                // rounding uncertainty when checking raw-value aggregation.
                let certain_wins = deltas.iter().filter(|delta| **delta < -0.11).count() as f64
                    / deltas.len() as f64;
                let possible_wins = deltas.iter().filter(|delta| **delta <= 0.11).count() as f64
                    / deltas.len() as f64;
                let actual_wins = pair["improved_fraction"].as_f64().unwrap();
                assert!(actual_wins >= certain_wins && actual_wins <= possible_wins);
                let expected_median = median(&mut deltas);
                let p95 = deltas[(deltas.len() * 95).div_ceil(100) - 1];
                assert!(
                    (pair["delta_median_cm"].as_f64().unwrap() - expected_median).abs() <= 0.15
                );
                assert!((pair["delta_p95_cm"].as_f64().unwrap() - p95).abs() <= 0.15);
            }
        }
    }
    let actual = scenario["actual"].as_array().unwrap();
    assert_eq!(actual.len(), 2);
    for value in actual {
        assert!(value["report"]["combined"].get("real_losses").is_some());
        let losses = value["report"]["combined"]["real_losses"]
            .as_object()
            .unwrap();
        assert_eq!(
            losses
                .values()
                .map(|loss| loss["count"].as_u64().unwrap())
                .sum::<u64>(),
            1
        );
        assert_eq!(
            value["report"]["combined"]["tracking"]["differences_other"],
            0
        );
    }
}

#[test]
fn cross_validation_replays_each_night_and_breaks_identical_scores_in_variant_order() {
    let one = Fixture::new(&flat(205));
    let two = Fixture::new(&flat(205));
    let three = Fixture::new(&flat(205));
    let bytes = output(
        &[&one.0, &two.0, &three.0],
        &[
            "--variant",
            "first=joint",
            "--variant",
            "second=joint",
            "--cv",
            "--json",
        ],
    );
    let summary: Value = serde_json::from_slice(&bytes).unwrap();
    let scenario = &summary["scenarios"][0];
    let cv = &scenario["cv"];
    assert_eq!(cv["complete_nights"], 3);
    assert_eq!(cv["improved_nights"], 0);
    assert_eq!(cv["delta_median_cm"], 0.0);
    let folds = cv["folds"].as_array().unwrap();
    assert_eq!(folds.len(), 3);
    for (i, fold) in folds.iter().enumerate() {
        assert_eq!(fold["night"], i + 1);
        assert_eq!(fold["selected"], "first");
        assert_eq!(fold["m_cm"], 0.0);
        assert_eq!(fold["baseline_m_cm"], 0.0);
        assert_eq!(fold["hold_m_cm"], 0.0);
    }
}

#[test]
fn added_flags_alone_use_joint_and_keep_ordinary_and_simultaneous_windows_separate() {
    let fixture = Fixture::new(&private_rows(45));
    let rows = json_lines(&output(&[&fixture.0], &["--intervals", "--together"]));
    assert!(!rows.is_empty());
    assert!(rows.iter().any(|row| row["together"] == true));
    assert!(rows.iter().any(|row| row["together"] == false));
    for row in &rows {
        let variants = row["variants"].as_object().unwrap();
        assert_eq!(variants.len(), 1);
        assert!(variants.contains_key("joint"));
    }
    for args in [vec!["--together"], vec!["--together", "--json"]] {
        let bytes = output(&[&fixture.0], &args);
        assert_eq!(bytes, output(&[&fixture.0], &args));
    }
}

fn boundary_rows(other_first: bool) -> Vec<Row> {
    let mut rows = vec![header(), space(0)];
    for tick in 0..=350 {
        let t = tick * 100_000;
        let mut hmd = vr(
            t,
            [0.0, if t < 30_000_000 { 1.7 } else { 1.5 }, 0.0],
            [1.0, 0.0, 0.0, 0.0],
        );
        if let Row::Vr(value) = &mut hmd {
            value.dev.truncate(1);
        }
        rows.push(hmd);
        let q = if t > 30_000_000 {
            Quat::yaw(20_f64.to_radians())
        } else {
            Quat::IDENTITY
        };
        let target = pose(
            t,
            'A',
            1,
            [0.0, 1.0, 0.0],
            [q.w as f32, q.x as f32, q.y as f32, q.z as f32],
            2,
        );
        let other = pose(
            t,
            'B',
            2,
            [0.0, if t < 30_000_000 { 1.1 } else { 0.91 }, 0.0],
            [1.0, 0.0, 0.0, 0.0],
            2,
        );
        if other_first && t == 30_000_000 {
            rows.extend([other, target]);
        } else {
            rows.extend([target, other]);
        }
    }
    rows
}

const BOUNDARY_VARIANT: &str =
    "test=joint,gate=turn,ready_samples=1,ready_pairs=1,settle_s=0,offset_tau_s=0";

#[test]
fn simultaneous_forks_start_before_any_boundary_row_and_keep_preboundary_inputs() {
    use openut_space::estimate::{Phase, ReferenceId};
    let mut recorded = Vec::new();
    for other_first in [false, true] {
        let fixture = Fixture::new(&boundary_rows(other_first));
        let options = parse_args(
            [
                fixture.0.as_os_str().to_owned(),
                OsString::from("--set"),
                OsString::from("horizon_s=0.1,0.2"),
                OsString::from("--variant"),
                OsString::from(BOUNDARY_VARIANT),
            ]
            .into_iter(),
        )
        .unwrap()
        .unwrap();
        let mut samples = Vec::new();
        replay::observe_artificial(
            &fixture.0,
            3_000_000,
            &options,
            &options.variants[0],
            true,
            &mut |target, sample, references, output| {
                if target != replay::Key('A', 1) {
                    return;
                }
                assert_eq!(sample.status, 4);
                assert_eq!(sample.velocity, Vec3::ZERO);
                assert!(
                    references
                        .iter()
                        .filter(|r| matches!(r.id, ReferenceId::Tracker(_)))
                        .all(|r| !r.valid)
                );
                if sample.dev == 2 {
                    assert_eq!(sample.position.y, f64::from(1.1_f32));
                }
                if sample.at_us == 30_000_000 {
                    let hmd = references
                        .iter()
                        .find(|r| r.id == ReferenceId::Hmd)
                        .unwrap();
                    assert_eq!(hmd.position.y, 1.5);
                    assert_eq!(hmd.at_us, 30_000_000);
                }
                if sample.dev == 1 && sample.at_us == 30_200_000 {
                    assert_eq!(output.phase, Phase::Estimating);
                    assert!(output.clamped);
                    assert!((output.position.y - 0.95).abs() < 1e-7, "{output:?}");
                }
                samples.push((*sample, output.clone()));
            },
        )
        .unwrap();
        assert_eq!(samples.len(), 60);
        samples.sort_by_key(|(sample, _)| (sample.at_us, sample.dev));
        recorded.push(samples);
        let rows = json_lines(&output(
            &[&fixture.0],
            &[
                "--set",
                "horizon_s=0.1,0.2",
                "--variant",
                BOUNDARY_VARIANT,
                "--intervals",
                "--together",
            ],
        ));
        let keys = |together: bool| {
            rows.iter()
                .filter(|row| row["together"] == together)
                .map(|row| {
                    (
                        row["tracker"].clone(),
                        row["length_s"].clone(),
                        row["start_s"].clone(),
                        row["learn_min"].clone(),
                        row["hold"].clone(),
                    )
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(keys(false), keys(true));
    }
    assert_eq!(recorded[0], recorded[1]);
}

#[test]
fn interval_start_age_uses_boundary_physical_resets_but_preserves_interior_age() {
    for (boundary_reset, interior_reset, expected) in [
        (false, false, 0.5),
        (true, false, 0.0),
        (false, true, 0.5),
        (true, true, 0.0),
    ] {
        let mut rows = boundary_rows(true);
        // The first target input follows t0. An intervening reset must not
        // rewrite the physical age that belonged to the selected start.
        rows.retain(
            |row| !matches!(row, Row::Pose(pose) if pose.dev == Some(1) && pose.t == 30_000_000),
        );
        for t in [
            boundary_reset.then_some(30_000_000),
            interior_reset.then_some(30_050_000),
        ]
        .into_iter()
        .flatten()
        {
            let Row::Space(mut value) = space(t) else {
                unreachable!()
            };
            value.cause = mr::SpaceCause::Calibration;
            rows.push(Row::Space(value));
        }
        rows.sort_by_key(|row| row.t().unwrap_or(0));
        let fixture = Fixture::new(&rows);
        let intervals = json_lines(&output(
            &[&fixture.0],
            &["--variant", "test=joint", "--intervals", "--together"],
        ));
        let selected: Vec<_> = intervals
            .iter()
            .filter(|row| {
                row["tracker"] == "A / 1" && row["length_s"] == 3.0 && row["start_s"] == 30.0
            })
            .collect();
        assert_eq!(selected.len(), 2, "{intervals:?}");
        for row in selected {
            assert_eq!(row["learn_min"], expected, "{row:?}");
        }
    }
}

#[test]
fn boundary_reconnect_and_calibration_after_the_first_pose_still_stamp_zero_start_age() {
    for reconnect in [false, true] {
        let mut rows = boundary_rows(false);
        let t = 30_000_000;
        let reset = if reconnect {
            Row::Est(mr::Est {
                t,
                dev: 1,
                event: "reset".to_owned(),
                reference: None,
                score_mm: None,
                offset_mm: 0,
                reason: Some("reconnect".to_owned()),
            })
        } else {
            let Row::Space(mut value) = space(t) else {
                unreachable!()
            };
            value.cause = mr::SpaceCause::Calibration;
            Row::Space(value)
        };
        rows.push(reset);
        // Stable sorting puts the reset after both same-time pose rows. Its
        // timestamp still belongs to the selected start, not to its interior.
        rows.sort_by_key(|row| row.t().unwrap_or(0));
        let fixture = Fixture::new(&rows);
        let intervals = json_lines(&output(
            &[&fixture.0],
            &["--variant", "test=joint", "--intervals", "--together"],
        ));
        let selected: Vec<_> = intervals
            .iter()
            .filter(|row| {
                row["tracker"] == "A / 1" && row["length_s"] == 3.0 && row["start_s"] == 30.0
            })
            .collect();
        assert_eq!(selected.len(), 2);
        for row in selected {
            assert_eq!(row["learn_min"], 0.0, "{row:?}");
        }
    }
}

#[test]
fn calibration_resets_readiness_epochs_and_interval_learning_age() {
    let mut rows = private_rows(135);
    let Row::Space(mut calibration) = space(65_000_000) else {
        unreachable!()
    };
    calibration.cause = mr::SpaceCause::Calibration;
    rows.push(Row::Space(calibration));
    rows.sort_by_key(|row| row.t().unwrap_or(0));
    let fixture = Fixture::new(&rows);
    let args = [
        "--variant",
        "test=ridge,ready_samples=2,ready_pairs=1,ridge_ready_samples=2",
        "--json",
    ];
    let summary: Value = serde_json::from_slice(&output(&[&fixture.0], &args)).unwrap();
    let readiness = summary["scenarios"][0]["readiness"].as_array().unwrap();
    let initial: Vec<_> = readiness
        .iter()
        .filter(|row| row["tracker"] == "A / 1" && row["reset_s"] == 0.0)
        .collect();
    let reset: Vec<_> = readiness
        .iter()
        .filter(|row| row["tracker"] == "A / 1" && row["reset_s"] == 65.0)
        .collect();
    assert_eq!(initial.len(), 1, "{readiness:?}");
    assert_eq!(reset.len(), 1, "{readiness:?}");
    for ready in [initial[0], reset[0]] {
        for key in ["full_min", "empty_min", "joint_min"] {
            assert!(
                ready[key].as_f64().is_some_and(|v| (0.0..1.1).contains(&v)),
                "{ready}"
            );
        }
    }
    let mut interval_args = args[..args.len() - 1].to_vec();
    interval_args.push("--intervals");
    let intervals = json_lines(&output(&[&fixture.0], &interval_args));
    let after: Vec<_> = intervals
        .iter()
        .filter(|row| row["tracker"] == "A / 1" && row["start_s"] == 90.0)
        .collect();
    assert!(!after.is_empty());
    for row in after {
        assert_eq!(row["learn_min"], 0.4);
    }
    let learning = summary["scenarios"][0]["learning"].as_array().unwrap();
    assert!(
        learning.iter().any(
            |row| row["learn_min"] == "0-5" && row["intervals"].as_u64().is_some_and(|v| v > 0)
        )
    );
}

#[test]
fn interval_and_readiness_times_are_relative_to_the_first_recorded_row() {
    let rows = private_rows(45);
    let unshifted = Fixture::new(&rows);
    let mut shifted = rows;
    for row in &mut shifted {
        match row {
            Row::Space(row) => row.t += 123_000_000,
            Row::Pose(row) => row.t += 123_000_000,
            Row::Vr(row) => row.t += 123_000_000,
            _ => {}
        }
    }
    let shifted = Fixture::new(&shifted);
    let intervals = output(&[&unshifted.0], &["--intervals"]);
    assert_eq!(intervals, output(&[&shifted.0], &["--intervals"]));
    for row in json_lines(&intervals) {
        assert_eq!(row["start_s"], 30.0);
    }
    let summary: Value = serde_json::from_slice(&output(
        &[&shifted.0],
        &["--variant", "test=joint", "--json"],
    ))
    .unwrap();
    let readiness = summary["scenarios"][0]["readiness"].as_array().unwrap();
    assert!(!readiness.is_empty());
    for row in readiness {
        assert_eq!(row["reset_s"], 0.0);
    }
}

#[test]
fn recorded_float_boundaries_classify_three_and_ten_cm_and_the_inclusive_first_quarter() {
    for (maximum, early, quarter_included, expected) in [
        (0.029_f32, 0.029_f32, true, "still"),
        (0.03, 0.03, true, "other"),
        (0.10, 0.10, true, "moving"),
        (0.10, 0.03, true, "late"),
        (0.10, 0.03, false, "moving"),
    ] {
        let mut rows = flat(45);
        for row in &mut rows {
            if let Row::Pose(pose) = row
                && (30_000_000..40_000_000).contains(&pose.t)
            {
                let early_end = if quarter_included {
                    32_500_000
                } else {
                    32_400_000
                };
                let x = if pose.t <= early_end { early } else { maximum };
                pose.p = Some([x, 0.0, 0.0]);
            }
        }
        let fixture = Fixture::new(&rows);
        let rows = json_lines(&output(&[&fixture.0], &["--intervals"]));
        let row = rows
            .iter()
            .find(|row| {
                row["length_s"] == 10.0 && row["tracker"] == "A / 1" && row["start_s"] == 30.0
            })
            .unwrap();
        assert_eq!(
            row["motion"], expected,
            "max={maximum} early={early} inclusive={quarter_included}"
        );
    }
}

#[test]
fn torso_est_omitted_keeps_old_fields_and_explicit_zero_is_recorded_only_as_requested() {
    let fixture = Fixture::new(&private_rows(6));
    for suffix in [vec![], vec!["--json"], vec!["--intervals"]] {
        let mut zero = suffix.clone();
        zero.extend(["--set", "torso_est=0"]);
        let omitted = output(&[&fixture.0], &suffix);
        assert!(!std::str::from_utf8(&omitted).unwrap().contains("torso_est"));
        let explicit = output(&[&fixture.0], &zero);
        if suffix.contains(&"--intervals") {
            assert!(omitted == explicit, "intervals have no settings metadata");
        } else {
            assert!(
                std::str::from_utf8(&explicit)
                    .unwrap()
                    .contains("torso_est")
            );
        }
    }
}
