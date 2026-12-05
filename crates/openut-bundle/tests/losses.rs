use std::collections::BTreeSet;

use openut_bundle::join::{FileInfo, JoinConfig, join_files};
use openut_bundle::loss::{Kind, LossAnalyzer, LossConfig, LossReport, OtherTrackers};
use openut_bundle::{Column, Columns, CsvReader, Date, Row, TimeConfig, Timestamp};

const STEP_US: i64 = 40_000;
const RUN_AT_US: i64 = 146_000_000;
const LOSS_AT_US: i64 = 150_000_000;
const RECOVER_AT_US: i64 = 151_000_000;
const END_US: i64 = 180_000_000;
const BINS: [f64; 8] = [0.10, 0.12, 0.13, 0.14, 0.15, 0.16, 0.17, 0.22];

#[derive(Clone, Copy)]
enum Orientation {
    Missing,
    Yaw(f64),
    WrappedYaw,
    NearGimbal,
}

#[derive(Clone, Copy)]
struct Case {
    orientation: Orientation,
    first_bin_m: f64,
    motion_scale: f64,
    direction_cos: f64,
    feature_drop: bool,
    loss: bool,
    channel: Column,
    include_cv: bool,
    origin_m: f64,
}

impl Default for Case {
    fn default() -> Self {
        Self {
            orientation: Orientation::Yaw(0.0),
            first_bin_m: BINS[0],
            motion_scale: 1.0,
            direction_cos: 1.0,
            feature_drop: false,
            loss: true,
            channel: Column::ImuPos,
            include_cv: true,
            origin_m: 0.0,
        }
    }
}

fn time(us: i64) -> String {
    format!(
        "2026-12-03 01:{:02}:{:02}.{:03}",
        us / 60_000_000,
        us / 1_000_000 % 60,
        us % 1_000_000 / 1_000
    )
}

fn time_config() -> TimeConfig {
    TimeConfig {
        date: Date::new(2026, 12, 3).unwrap(),
        utc_offset_minutes: 0,
    }
}

fn progress(us: i64) -> f64 {
    ((us - RUN_AT_US) as f64 / (LOSS_AT_US - STEP_US - RUN_AT_US) as f64).clamp(0.0, 1.0)
}

fn position(us: i64, case: Case) -> [f64; 3] {
    let mut result = [case.origin_m, 0.0, 0.0];
    for (index, mut distance) in BINS.into_iter().enumerate() {
        if index == 0 {
            distance = case.first_bin_m;
        }
        let fraction =
            ((us - RUN_AT_US - index as i64 * 500_000) as f64 / 500_000.0).clamp(0.0, 1.0);
        let direction = if index == 0 {
            [1.0, 0.0, 0.0]
        } else {
            [
                case.direction_cos,
                (1.0 - case.direction_cos.powi(2)).sqrt(),
                0.0,
            ]
        };
        for axis in 0..3 {
            result[axis] += distance * case.motion_scale * fraction * direction[axis];
        }
    }
    result
}

fn csv(case: Case) -> String {
    let mut header = "SYS_ENQTS,pose_tracking_status,IMU_pose_x,IMU_pose_y,IMU_pose_z,inlier,CurLuma[0],CurLuma[1],Gain[0],Gain[1]".to_owned();
    if !matches!(case.orientation, Orientation::Missing) {
        header.push_str(",IMU_Yaw,IMU_Pitch,IMU_Roll");
    }
    if case.include_cv {
        header.push_str(",CV_pose_x (mm),CV_pose_y,CV_pose_z");
    }
    // An unselected source field must never reach public diagnostics.
    header.push_str(",unselected_source\n");
    for us in (0..=END_US).step_by(STEP_US as usize) {
        let moving = position(us, case);
        let stationary = [case.origin_m, 0.0, 0.0];
        let imu = if case.channel == Column::ImuPos {
            moving
        } else {
            stationary
        };
        let cv = if case.channel == Column::CvPos {
            moving
        } else {
            stationary
        };
        let status = if case.loss && (LOSS_AT_US..RECOVER_AT_US).contains(&us) {
            301
        } else {
            200
        };
        let inlier = if case.feature_drop
            && (140_000_000..LOSS_AT_US).contains(&us)
            && !(RUN_AT_US..RUN_AT_US + 500_000).contains(&us)
        {
            20
        } else {
            80
        };
        header.push_str(&format!(
            "{},{status},{:.6},{:.6},{:.6},{inlier},100,100,10,10",
            time(us),
            imu[0] * 1000.0,
            imu[1] * 1000.0,
            imu[2] * 1000.0
        ));
        let fraction = progress(us);
        match case.orientation {
            Orientation::Missing => (),
            Orientation::Yaw(degrees) => {
                header.push_str(&format!(",{:.9},0,0", degrees * fraction))
            }
            Orientation::WrappedYaw => {
                let yaw = 179.0 + 2.0 * fraction;
                let yaw = if yaw > 180.0 { yaw - 360.0 } else { yaw };
                header.push_str(&format!(",{yaw:.9},0,0"));
            }
            Orientation::NearGimbal => header.push_str(&format!(
                ",{:.9},89,{:.9}",
                120.0 * fraction,
                -120.0 * fraction
            )),
        }
        if case.include_cv {
            header.push_str(&format!(
                ",{:.6},{:.6},{:.6}",
                cv[0] * 1000.0,
                cv[1] * 1000.0,
                cv[2] * 1000.0
            ));
        }
        header.push_str(",PRIVATE_SYNTHETIC_FOLDER\n");
    }
    header
}

fn analyze(case: Case, config: LossConfig, others: Option<&mut dyn OtherTrackers>) -> LossReport {
    let text = csv(case);
    let mut analyzer = LossAnalyzer::new(config).unwrap();
    if let Some(others) = others {
        analyzer = analyzer.with_others(others);
    }
    let input = join_files(
        &[FileInfo { folder: 0 }],
        JoinConfig::default(),
        |_| {
            CsvReader::new(
                [text.as_bytes()].into_iter(),
                Columns::default(),
                time_config(),
            )
        },
        |row| analyzer.push(row).unwrap(),
    )
    .unwrap();
    assert_eq!(
        input.input.unparsed, 0,
        "synthetic fixture must be valid CSV"
    );
    assert!(
        input.input.rows > 0,
        "synthetic fixture must supply records"
    );
    analyzer.finish()
}

fn only_loss(report: &LossReport) -> &openut_bundle::loss::Loss {
    assert_eq!(report.losses.len(), 1, "{report:#?}");
    &report.losses[0]
}

#[test]
fn accelerating_translation_is_classified_before_simultaneous_feature_loss() {
    let case = Case {
        feature_drop: true,
        ..Case::default()
    };
    let report = analyze(case, LossConfig::default(), None);
    let loss = only_loss(&report);
    assert_eq!(loss.kind, Kind::Runaway, "{loss:#?}");
    assert_eq!(loss.checks.get("runaway"), Some(&Some(true)));
    assert_eq!(loss.checks.get("crash"), Some(&None));
    assert!(loss.unchecked.contains_key("crash"));
    assert!(
        report.runaway_candidates.is_empty(),
        "a run attached to a loss is not an unrelated candidate"
    );
    let evidence = loss.runaway.as_ref().unwrap();
    assert!(evidence.path_m >= 1.0);
    assert!(evidence.first_bin_m >= 0.05);
    assert!(evidence.last_bin_m >= evidence.first_bin_m * 2.0);
    assert!(!evidence.others_checked);
    assert_eq!(evidence.others_max_m, None);

    let stationary = analyze(
        Case {
            motion_scale: 0.0,
            ..case
        },
        LossConfig::default(),
        None,
    );
    assert_eq!(only_loss(&stationary).kind, Kind::VisualFeatures);
}

#[test]
fn yaw_changes_wrap_and_gimbal_ambiguity_follow_the_documented_conservative_rule() {
    for (orientation, runaway) in [
        (Orientation::Yaw(20.0), true),
        (Orientation::Yaw(40.0), false),
        (Orientation::WrappedYaw, true),
        (Orientation::NearGimbal, false),
    ] {
        let report = analyze(
            Case {
                orientation,
                ..Case::default()
            },
            LossConfig {
                runaway_max_turn_deg: Some(30.0),
                ..LossConfig::default()
            },
            None,
        );
        let loss = only_loss(&report);
        assert_eq!(loss.kind == Kind::Runaway, runaway, "{loss:#?}");
        if runaway {
            let angle = loss.runaway.as_ref().unwrap().turn_deg.unwrap();
            assert!(angle <= 30.0);
            if matches!(orientation, Orientation::WrappedYaw) {
                assert!((angle - 2.0).abs() < 1e-6, "{angle}");
            }
        }
    }
}

#[test]
fn orientation_is_optional_but_selecting_an_absent_pose_channel_is_unchecked() {
    let report = analyze(
        Case {
            orientation: Orientation::Missing,
            ..Case::default()
        },
        LossConfig::default(),
        None,
    );
    let loss = only_loss(&report);
    assert_eq!(loss.kind, Kind::Runaway);
    assert_eq!(loss.runaway.as_ref().unwrap().turn_deg, None);

    let config = LossConfig {
        runaway_pose: Column::CvPos,
        ..LossConfig::default()
    };
    let missing = analyze(
        Case {
            include_cv: false,
            ..Case::default()
        },
        config,
        None,
    );
    let loss = only_loss(&missing);
    assert_eq!(loss.kind, Kind::Unknown);
    assert_eq!(loss.checks.get("runaway"), Some(&None));
    assert!(loss.unchecked.contains_key("runaway"));
}

#[test]
fn changing_the_pose_channel_changes_which_trajectory_is_examined() {
    let case = Case {
        channel: Column::CvPos,
        ..Case::default()
    };
    let imu = analyze(case, LossConfig::default(), None);
    assert_ne!(only_loss(&imu).kind, Kind::Runaway);
    let cv = analyze(
        case,
        LossConfig {
            runaway_pose: Column::CvPos,
            ..LossConfig::default()
        },
        None,
    );
    assert_eq!(only_loss(&cv).kind, Kind::Runaway);
}

#[test]
fn insufficient_path_or_a_direction_break_does_not_become_runaway() {
    let short = analyze(
        Case {
            motion_scale: 0.8,
            ..Case::default()
        },
        LossConfig::default(),
        None,
    );
    assert_ne!(only_loss(&short).kind, Kind::Runaway);
    for (cosine, runaway) in [(0.900001, true), (0.899999, false)] {
        let report = analyze(
            Case {
                direction_cos: cosine,
                ..Case::default()
            },
            LossConfig::default(),
            None,
        );
        assert_eq!(
            only_loss(&report).kind == Kind::Runaway,
            runaway,
            "cosine {cosine}: {report:#?}"
        );
    }
    // The first 0.5-second bin contains 0.48 seconds of observed motion.
    for (distance, runaway) in [(0.0521, true), (0.0520, false)] {
        let report = analyze(
            Case {
                first_bin_m: distance,
                ..Case::default()
            },
            LossConfig::default(),
            None,
        );
        assert_eq!(
            only_loss(&report).kind == Kind::Runaway,
            runaway,
            "distance {distance}: {report:#?}"
        );
    }
}

struct ReplayedOther {
    rows: Vec<Row>,
    poses: BTreeSet<Column>,
    missing: bool,
}

impl ReplayedOther {
    fn new(displacement_m: f64) -> Self {
        let mut text =
            "SYS_ENQTS,pose_tracking_status,IMU_pose_x,IMU_pose_y,IMU_pose_z,inlier\n".to_owned();
        for us in (0..=END_US).step_by(STEP_US as usize) {
            text.push_str(&format!(
                "{},200,{:.6},0,0,80\n",
                time(us),
                displacement_m * progress(us) * 1000.0
            ));
        }
        let mut reader = CsvReader::new(
            [text.as_bytes()].into_iter(),
            Columns::default(),
            time_config(),
        );
        let rows = reader.by_ref().collect::<Result<Vec<_>, _>>().unwrap();
        assert_eq!(reader.stats().unparsed, 0);
        assert!(!rows.is_empty());
        Self {
            rows,
            poses: BTreeSet::new(),
            missing: false,
        }
    }
}

impl OtherTrackers for ReplayedOther {
    fn max_displacement(&mut self, start: Timestamp, end: Timestamp, pose: Column) -> Option<f64> {
        self.poses.insert(pose);
        if self.missing {
            return None;
        }
        let before = self
            .rows
            .iter()
            .find(|row| row.time == start)?
            .vector(pose)?;
        let after = self.rows.iter().find(|row| row.time == end)?.vector(pose)?;
        Some(
            before
                .into_iter()
                .zip(after)
                .map(|(a, b)| (a - b).powi(2))
                .sum::<f64>()
                .sqrt(),
        )
    }
}

#[test]
fn other_tracker_motion_is_checked_at_the_run_interval_and_can_reject_runaway() {
    for (movement, runaway) in [(0.3, true), (0.301, false)] {
        let mut other = ReplayedOther::new(movement);
        let report = analyze(Case::default(), LossConfig::default(), Some(&mut other));
        let loss = only_loss(&report);
        assert_eq!(
            loss.kind == Kind::Runaway,
            runaway,
            "movement {movement}: {loss:#?}"
        );
        assert_eq!(other.poses, BTreeSet::from([Column::ImuPos]));
        if runaway {
            let evidence = loss.runaway.as_ref().unwrap();
            assert!(evidence.others_checked);
            assert!((evidence.others_max_m.unwrap() - movement).abs() < 1e-9);
        }
    }
    let mut missing = ReplayedOther::new(0.0);
    missing.missing = true;
    let report = analyze(Case::default(), LossConfig::default(), Some(&mut missing));
    let loss = only_loss(&report);
    assert_ne!(loss.kind, Kind::Runaway);
    assert_eq!(loss.checks.get("runaway"), Some(&None));
    assert!(loss.unchecked.contains_key("runaway"));
}

#[test]
fn three_quiet_minutes_have_no_losses_or_runaway_candidates() {
    let report = analyze(
        Case {
            motion_scale: 0.0,
            loss: false,
            ..Case::default()
        },
        LossConfig::default(),
        None,
    );
    assert!(report.losses.is_empty());
    assert!(report.runaway_candidates.is_empty());
    assert_eq!(report.totals.losses, 0);
    assert_eq!(report.totals.lost_s, 0.0);
}

#[test]
fn an_accelerating_run_without_loss_is_reported_as_a_candidate() {
    let report = analyze(
        Case {
            loss: false,
            ..Case::default()
        },
        LossConfig::default(),
        None,
    );
    assert!(report.losses.is_empty());
    assert!(!report.runaway_candidates.is_empty(), "{report:#?}");
    assert!(
        report
            .runaway_candidates
            .iter()
            .all(|candidate| !candidate.lost)
    );
}

#[test]
fn public_diagnostics_keep_distances_without_source_names_or_coordinates() {
    let report = analyze(
        Case {
            origin_m: 123.456789,
            ..Case::default()
        },
        LossConfig::default(),
        None,
    );
    assert_eq!(only_loss(&report).kind, Kind::Runaway);
    let text = format!("{report:#?}");
    for private in [
        "123.456789",
        "123456.789",
        "PRIVATE_SYNTHETIC_FOLDER",
        "unselected_source",
    ] {
        assert!(!text.contains(private), "{private} leaked in diagnostics");
    }
}

#[test]
fn the_measured_path_is_accepted_at_the_limit_but_not_just_above_it() {
    let baseline = analyze(Case::default(), LossConfig::default(), None);
    let distance = only_loss(&baseline).runaway.as_ref().unwrap().path_m;
    let at_limit = analyze(
        Case::default(),
        LossConfig {
            runaway_min_m: distance,
            ..LossConfig::default()
        },
        None,
    );
    assert_eq!(only_loss(&at_limit).kind, Kind::Runaway);
    let outside = analyze(
        Case::default(),
        LossConfig {
            runaway_min_m: f64::from_bits(distance.to_bits() + 1),
            ..LossConfig::default()
        },
        None,
    );
    assert_ne!(only_loss(&outside).kind, Kind::Runaway);
}

#[test]
fn a_new_session_finishes_the_previous_loss_and_starts_its_own_alignment() {
    let header = "SYS_ENQTS,pose_tracking_status,IMU_pose_x,IMU_pose_y,IMU_pose_z,inlier";
    let files = [
        format!(
            "{header}\n{},200,0,0,0,80\n{},200,0,0,0,80\n{},301,0,0,0,5\n",
            time(0),
            time(40_000),
            time(80_000)
        ),
        format!(
            "{header}\n{},301,0,0,0,5\n{},200,0,0,0,80\n",
            time(35_080_000),
            time(35_120_000)
        ),
    ];
    let mut analyzer = LossAnalyzer::new(LossConfig::default()).unwrap();
    let input = join_files(
        &[FileInfo { folder: 0 }, FileInfo { folder: 1 }],
        JoinConfig::default(),
        |index| {
            CsvReader::new(
                [files[index].as_bytes()].into_iter(),
                Columns::default(),
                time_config(),
            )
        },
        |row| analyzer.push(row).unwrap(),
    )
    .unwrap();
    assert_eq!(input.input.unparsed, 0);
    assert_eq!(input.input.rows, 5);
    let report = analyzer.finish();
    assert_eq!(report.losses.len(), 1);
    assert_eq!(report.startup.len(), 1);
    assert_eq!(report.chains.len(), 1);
    assert!(report.losses[0].unfinished);
    assert_eq!(report.losses[0].frames, 1);
    assert_eq!(report.losses[0].duration_s, 0.0);
    assert!(!report.startup[0].unfinished);
    assert!((report.startup[0].duration_s - 0.04).abs() < 1e-9);
    assert_ne!(report.losses[0].session, report.startup[0].session);
}
