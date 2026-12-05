use openut_bundle::join::{FileInfo, JoinConfig, join_files};
use openut_bundle::loss::{Kind, LossAnalyzer, LossConfig, LossReport, OtherTrackers};
use openut_bundle::{Column, Columns, CsvReader, Date, TimeConfig, Timestamp};

const LB_BINS: [f64; 8] = [0.09, 0.13, 0.19, 0.23, 0.39, 0.37, 0.31, 0.31];

#[derive(Clone, Copy)]
enum Rotation {
    Yaw,
    MissingColumn,
    MissingEndpoints,
}

fn csv(bins: [f64; 8], inlier: Option<u8>, rotation: Rotation, loss: bool, bin_ms: i64) -> String {
    let mut text =
        "SYS_ENQTS,pose_tracking_status,IMU_pose_x,IMU_pose_y,IMU_pose_z,inlier".to_owned();
    if !matches!(rotation, Rotation::MissingColumn) {
        text.push_str(",IMU_Yaw,IMU_Pitch,IMU_Roll");
    }
    text.push('\n');
    let run_end = 33_500;
    let run_start = run_end - 8 * bin_ms;
    for ms in (0..=35_000_i64).step_by(20) {
        let position: f64 = bins
            .into_iter()
            .enumerate()
            .map(|(index, distance)| {
                distance
                    * ((ms - run_start - index as i64 * bin_ms) as f64 / bin_ms as f64)
                        .clamp(0.0, 1.0)
            })
            .sum();
        let status = if loss && (34_000..34_100).contains(&ms) {
            301
        } else {
            200
        };
        let inlier = inlier.map(|value| value.to_string()).unwrap_or_default();
        text.push_str(&format!(
            "{}.{:03},{status},{:.6},456789,678901,{inlier}",
            ms / 1_000,
            ms % 1_000,
            123456.789 + position * 1_000.0,
        ));
        if !matches!(rotation, Rotation::MissingColumn) {
            if matches!(rotation, Rotation::MissingEndpoints) && ms >= run_end {
                text.push_str(",,,");
            } else {
                let progress = ((ms - run_start) as f64 / (8 * bin_ms) as f64).clamp(0.0, 1.0);
                text.push_str(&format!(",{:.9},0,0", 67.0 * progress));
            }
        }
        text.push('\n');
    }
    text
}

fn analyze(text: &str, config: LossConfig, others: Option<&mut dyn OtherTrackers>) -> LossReport {
    let mut analyzer = LossAnalyzer::new(config).unwrap();
    if let Some(others) = others {
        analyzer = analyzer.with_others(others);
    }
    let report = join_files(
        &[FileInfo { folder: 0 }],
        JoinConfig::default(),
        |_| {
            CsvReader::new(
                [text.as_bytes()].into_iter(),
                Columns::default(),
                TimeConfig {
                    date: Date::new(2026, 12, 5).unwrap(),
                    utc_offset_minutes: 0,
                },
            )
        },
        |row| analyzer.push(row).unwrap(),
    )
    .unwrap();
    assert_eq!(report.input.unparsed, 0);
    analyzer.finish()
}

fn one_loss(report: &LossReport) -> &openut_bundle::loss::Loss {
    assert_eq!(report.losses.len(), 1);
    &report.losses[0]
}

fn lower_initial_inliers(text: &str, bins: usize) -> String {
    let mut text = text
        .lines()
        .map(|line| {
            let mut fields = line.split(',').collect::<Vec<_>>();
            if fields[0]
                .parse::<f64>()
                .is_ok_and(|time| (29.5..29.5 + bins as f64 * 0.5).contains(&time))
            {
                fields[5] = "40";
            }
            fields.join(",")
        })
        .collect::<Vec<_>>()
        .join("\n");
    text.push('\n');
    text
}

#[test]
fn lb_shape_matches_by_default_and_explicit_turn_limit_explains_the_rejection() {
    let text = csv(LB_BINS, Some(67), Rotation::Yaw, true, 500);
    let report = analyze(&text, LossConfig::default(), None);
    let loss = one_loss(&report);
    assert_eq!(loss.kind, Kind::Runaway);
    assert!(loss.runaway_nearest.is_none());
    assert!((loss.runaway.as_ref().unwrap().turn_deg.unwrap() - 67.0).abs() < 1e-6);
    assert_eq!(LossConfig::default().runaway_max_turn_deg, None);

    let report = analyze(
        &text,
        LossConfig {
            runaway_max_turn_deg: Some(30.0),
            ..LossConfig::default()
        },
        None,
    );
    let loss = one_loss(&report);
    assert_eq!(loss.kind, Kind::Unknown);
    assert_eq!(loss.checks["runaway"], Some(false));
    let nearest = loss.runaway_nearest.as_ref().unwrap();
    assert_eq!(nearest.failed, ["d"]);
    assert!(nearest.unchecked.is_empty());
    assert_eq!(nearest.bins, 8);
    assert_eq!(nearest.min_cos, Some(1.0));
    assert!((nearest.path_m - LB_BINS.iter().sum::<f64>()).abs() < 1e-8);
    assert!((nearest.turn_deg.unwrap() - 67.0).abs() < 1e-6);
    assert!(!nearest.others_checked);
}

#[test]
fn nearest_reports_each_failed_threshold_and_keeps_condition_order() {
    for (bins, inlier, expected) in [
        (LB_BINS, 40, vec!["e"]),
        (
            [0.06, 0.07, 0.08, 0.09, 0.10, 0.12, 0.14, 0.14],
            67,
            vec!["b"],
        ),
        ([0.2; 8], 67, vec!["c"]),
        ([0.1; 8], 40, vec!["b", "c", "e"]),
    ] {
        let text = csv(bins, Some(inlier), Rotation::Yaw, true, 500);
        let report = analyze(&text, LossConfig::default(), None);
        let loss = one_loss(&report);
        assert_ne!(loss.kind, Kind::Runaway);
        assert_eq!(loss.runaway_nearest.as_ref().unwrap().failed, expected);
    }
    let text = csv([0.1; 8], Some(40), Rotation::Yaw, true, 500);
    let mut other = Other(Some(0.5));
    let report = analyze(
        &text,
        LossConfig {
            runaway_max_turn_deg: Some(30.0),
            ..LossConfig::default()
        },
        Some(&mut other),
    );
    assert_eq!(
        one_loss(&report).runaway_nearest.as_ref().unwrap().failed,
        ["b", "c", "d", "e", "f"]
    );
}

#[test]
fn low_inlier_only_in_the_first_bin_preserves_a_qualifying_suffix() {
    let baseline = csv(LB_BINS, Some(67), Rotation::Yaw, true, 500);
    let text = lower_initial_inliers(&baseline, 1);
    let full = analyze(&baseline, LossConfig::default(), None);
    let suffix = analyze(&text, LossConfig::default(), None);
    let loss = one_loss(&suffix);
    assert_eq!(loss.kind, Kind::Runaway);
    assert!(loss.runaway_nearest.is_none());
    let evidence = loss.runaway.as_ref().unwrap();
    assert!(evidence.start.micros > one_loss(&full).runaway.as_ref().unwrap().start.micros);
    assert!((evidence.path_m - 1.93).abs() < 1e-8);
    assert!((evidence.first_bin_m - 0.13).abs() < 1e-8);
    assert!((evidence.last_bin_m - 0.31).abs() < 1e-8);
    assert_eq!(evidence.inlier_first, 67.0);
    assert_eq!(evidence.start.micros, 30_000_000);
    assert_eq!(evidence.end.micros, 33_500_000);
}

#[test]
fn low_inlier_in_the_first_two_bins_rejects_every_otherwise_qualifying_subsequence() {
    let baseline = csv(LB_BINS, Some(67), Rotation::Yaw, true, 500);
    let report = analyze(
        &lower_initial_inliers(&baseline, 2),
        LossConfig::default(),
        None,
    );
    let loss = one_loss(&report);
    assert_eq!(loss.kind, Kind::Unknown);
    assert_eq!(loss.checks["runaway"], Some(false));
    let nearest = loss.runaway_nearest.as_ref().unwrap();
    assert_eq!(nearest.bins, 8);
    assert!((nearest.path_m - 2.02).abs() < 1e-8);
    assert_eq!(nearest.inlier_first, Some(40.0));
    assert_eq!(nearest.failed, ["e"]);
    assert!(nearest.unchecked.is_empty());
}

#[test]
fn other_recording_moves_only_during_bins_two_through_five() {
    let target = csv(LB_BINS, Some(67), Rotation::Yaw, true, 500);
    let stationary = csv([0.0; 8], Some(67), Rotation::MissingColumn, false, 500);
    let mut recording = stationary
        .lines()
        .enumerate()
        .map(|(index, line)| {
            if index == 0 {
                return line.to_owned();
            }
            let mut fields = line.split(',').map(str::to_owned).collect::<Vec<_>>();
            let time = fields[0].parse::<f64>().unwrap();
            fields[2] = format!(
                "{:.6}",
                777000.0 + 500.0 * ((time - 30.0) / 2.0).clamp(0.0, 1.0)
            );
            fields.join(",")
        })
        .collect::<Vec<_>>()
        .join("\n");
    recording.push('\n');
    let samples = CsvReader::new(
        [recording.as_bytes()].into_iter(),
        Columns::default(),
        TimeConfig {
            date: Date::new(2026, 12, 5).unwrap(),
            utc_offset_minutes: 0,
        },
    )
    .map(|row| {
        let row = row.unwrap();
        (row.time, row.vector(Column::ImuPos).unwrap())
    })
    .collect::<Vec<_>>();
    struct RecordedOther {
        samples: Vec<(Timestamp, [f64; 3])>,
        queried: Vec<(i64, i64)>,
    }
    impl OtherTrackers for RecordedOther {
        fn max_displacement(
            &mut self,
            start: Timestamp,
            end: Timestamp,
            pose: Column,
        ) -> Option<f64> {
            assert_eq!(pose, Column::ImuPos);
            self.queried.push((start.micros, end.micros));
            let mut rows = self
                .samples
                .iter()
                .filter(|(at, _)| (start.micros..=end.micros).contains(&at.micros));
            let (_, first) = rows.next()?;
            let (_, last) = rows.next_back()?;
            Some(
                (last[0] - first[0])
                    .hypot(last[1] - first[1])
                    .hypot(last[2] - first[2]),
            )
        }
    }
    let mut other = RecordedOther {
        samples,
        queried: Vec::new(),
    };
    let report = analyze(&target, LossConfig::default(), Some(&mut other));
    let loss = one_loss(&report);
    assert_eq!(loss.checks["runaway"], Some(false));
    let nearest = loss.runaway_nearest.as_ref().unwrap();
    assert_eq!(nearest.failed, ["f"]);
    assert!(nearest.unchecked.is_empty());
    assert_eq!(nearest.others_max_m, Some(0.5));
    assert!(nearest.others_checked);
    assert_eq!(nearest.bins, 8);
    assert!(!other.queried.is_empty());
    assert!(
        other
            .queried
            .iter()
            .all(|&(start, end)| start <= 30_000_000 && end >= 32_000_000)
    );
}

struct Other(Option<f64>);
impl OtherTrackers for Other {
    fn max_displacement(
        &mut self,
        _start: Timestamp,
        _end: Timestamp,
        _pose: Column,
    ) -> Option<f64> {
        self.0
    }
}

#[test]
fn other_motion_failure_and_missing_evidence_remain_distinct() {
    let text = csv(LB_BINS, Some(67), Rotation::Yaw, true, 500);
    for (movement, check, failed, unchecked) in [
        (Some(0.5), Some(false), vec!["f"], vec![]),
        (None, None, vec![], vec!["f"]),
    ] {
        let mut other = Other(movement);
        let report = analyze(&text, LossConfig::default(), Some(&mut other));
        let loss = one_loss(&report);
        assert_eq!(loss.checks["runaway"], check);
        let nearest = loss.runaway_nearest.as_ref().unwrap();
        assert_eq!(nearest.failed, failed);
        assert_eq!(nearest.unchecked, unchecked);
        assert!(nearest.others_checked);
        assert_eq!(nearest.others_max_m, movement);
    }
}

#[test]
fn missing_rotation_is_only_required_by_an_explicit_turn_condition() {
    for rotation in [Rotation::MissingColumn, Rotation::MissingEndpoints] {
        let text = csv(LB_BINS, Some(67), rotation, true, 500);
        let report = analyze(&text, LossConfig::default(), None);
        let loss = one_loss(&report);
        assert_eq!(loss.kind, Kind::Runaway);
        assert_eq!(loss.runaway.as_ref().unwrap().turn_deg, None);

        let report = analyze(
            &text,
            LossConfig {
                runaway_max_turn_deg: Some(30.0),
                ..LossConfig::default()
            },
            None,
        );
        let loss = one_loss(&report);
        if matches!(rotation, Rotation::MissingColumn) {
            assert_eq!(loss.kind, Kind::Runaway);
        } else {
            assert_eq!(loss.checks["runaway"], None);
            assert_eq!(
                loss.unchecked["runaway"],
                "orientation endpoints unavailable"
            );
            assert_eq!(loss.runaway_nearest.as_ref().unwrap().turn_deg, None);
        }
    }
}

#[test]
fn no_loss_candidates_use_the_optional_turn_condition_too() {
    let text = csv(LB_BINS, Some(67), Rotation::Yaw, false, 500);
    let report = analyze(&text, LossConfig::default(), None);
    assert!(report.losses.is_empty());
    assert!(!report.runaway_candidates.is_empty());
    assert!(
        report
            .runaway_candidates
            .iter()
            .any(|candidate| candidate.runaway.turn_deg.is_some_and(|turn| turn > 30.0))
    );
    let report = analyze(
        &text,
        LossConfig {
            runaway_max_turn_deg: Some(30.0),
            ..LossConfig::default()
        },
        None,
    );
    assert!(report.runaway_candidates.is_empty());
}

#[test]
fn no_recent_directional_motion_has_no_nearest_and_single_bins_have_no_cosine() {
    let text = csv([0.0; 8], Some(67), Rotation::Yaw, true, 500);
    let report = analyze(&text, LossConfig::default(), None);
    assert!(one_loss(&report).runaway_nearest.is_none());
    let text = csv(
        [0.2, -0.2, 0.2, -0.2, 0.2, -0.2, 0.2, -0.2],
        Some(40),
        Rotation::Yaw,
        true,
        250,
    );
    let report = analyze(
        &text,
        LossConfig {
            runaway_bin_s: 0.25,
            ..LossConfig::default()
        },
        None,
    );
    let nearest = one_loss(&report).runaway_nearest.as_ref().unwrap();
    assert_eq!(nearest.bins, 1);
    assert_eq!(nearest.min_cos, None);
    assert!(nearest.start.micros < nearest.end.micros);
}

#[test]
fn explicit_turn_thresholds_must_be_finite_and_nonnegative() {
    for value in [-1.0, f64::INFINITY, f64::NAN] {
        assert!(
            LossAnalyzer::new(LossConfig {
                runaway_max_turn_deg: Some(value),
                ..LossConfig::default()
            })
            .is_err()
        );
    }
    for value in [0.0, 30.0, 180.0] {
        assert!(
            LossAnalyzer::new(LossConfig {
                runaway_max_turn_deg: Some(value),
                ..LossConfig::default()
            })
            .is_ok()
        );
    }
}
