use openut_bundle::join::{FileInfo, JoinConfig, JoinReport, JoinedRow, join_files};
use openut_bundle::loss::{Kind, Loss, LossAnalyzer, LossConfig, LossReport};
use openut_bundle::{Column, Columns, CsvReader, Date, TimeConfig};

const LOSS_START_MS: u64 = 130_000;
const LOSS_END_MS: u64 = 132_000;

#[derive(Clone, Copy)]
struct Fixture {
    base_inlier: f64,
    pre_inlier: f64,
    pre_split_inlier: Option<(u64, f64)>,
    pre_luma: [f64; 2],
    pre_gain: [f64; 2],
    future_gain: f64,
    pre_fov: [f64; 2],
    include_luma: bool,
    include_gain: bool,
    include_exp: bool,
    include_fov: bool,
    omitted_pre_ms: Option<u64>,
    loss_peak_m: f64,
    loss_last_m: f64,
    recovery_m: f64,
    post_inlier: f64,
    post_rows: u64,
}

impl Default for Fixture {
    fn default() -> Self {
        Self {
            base_inlier: 100.0,
            pre_inlier: 30.0,
            pre_split_inlier: None,
            pre_luma: [100.0; 2],
            pre_gain: [50.0; 2],
            future_gain: 100.0,
            pre_fov: [100.0; 2],
            include_luma: true,
            include_gain: true,
            include_exp: false,
            include_fov: true,
            omitted_pre_ms: None,
            loss_peak_m: 0.0,
            loss_last_m: 0.0,
            recovery_m: 0.0,
            post_inlier: 80.0,
            post_rows: 251,
        }
    }
}

impl Fixture {
    fn csv(self) -> String {
        let mut names = vec![
            "SYS_ENQTS",
            "pose_tracking_status",
            "IMU_pose_x",
            "IMU_pose_y",
            "IMU_pose_z",
            "inlier",
            "reloc_success_total",
        ];
        if self.include_luma {
            names.extend(["CurLuma[0]", "CurLuma[1]"]);
        }
        if self.include_gain {
            names.extend(["Gain[0]", "Gain[1]"]);
        }
        if self.include_exp {
            names.extend(["Exp[0]", "Exp[1]"]);
        }
        if self.include_fov {
            names.extend(["FOV[0]", "FOV[1]"]);
        }
        let mut csv = format!("{}\n", names.join(","));
        let end = LOSS_END_MS + self.post_rows.saturating_sub(1) * 40;
        for ms in (0..=end).step_by(40) {
            if self.omitted_pre_ms == Some(ms) {
                continue;
            }
            let loss = (LOSS_START_MS..LOSS_END_MS).contains(&ms);
            let pre = (LOSS_START_MS - 10_000..LOSS_START_MS).contains(&ms);
            let post = ms >= LOSS_END_MS;
            let position_m = if loss {
                if ms == LOSS_START_MS + 400 {
                    self.loss_peak_m
                } else {
                    self.loss_last_m
                }
            } else if post {
                self.recovery_m
            } else {
                0.0
            };
            let inlier = if post {
                self.post_inlier
            } else if pre {
                self.pre_split_inlier
                    .filter(|(rows, _)| ms < LOSS_START_MS - 10_000 + rows * 40)
                    .map_or(self.pre_inlier, |(_, inlier)| inlier)
            } else {
                self.base_inlier
            };
            let mut values = vec![
                absolute(ms),
                if loss { "301" } else { "200" }.to_owned(),
                (position_m * 1_000.0).to_string(),
                "0".to_owned(),
                "0".to_owned(),
                inlier.to_string(),
                if ms >= LOSS_START_MS + 800 {
                    "121"
                } else {
                    "100"
                }
                .to_owned(),
            ];
            if self.include_luma {
                values.extend(if pre { self.pre_luma } else { [100.0; 2] }.map(|x| x.to_string()));
            }
            if self.include_gain {
                values.extend(
                    if pre {
                        self.pre_gain
                    } else if post {
                        [self.future_gain; 2]
                    } else {
                        [100.0; 2]
                    }
                    .map(|x| x.to_string()),
                );
            }
            if self.include_exp {
                values.extend(if pre { [50.0; 2] } else { [100.0; 2] }.map(|x| x.to_string()));
            }
            if self.include_fov {
                values.extend(if pre { self.pre_fov } else { [100.0; 2] }.map(|x| x.to_string()));
            }
            csv.push_str(&values.join(","));
            csv.push('\n');
        }
        csv
    }
}

fn absolute(ms: u64) -> String {
    let seconds = ms / 1_000;
    format!(
        "2026-12-03 01:{:02}:{:02}.{:03}",
        seconds / 60,
        seconds % 60,
        ms % 1_000,
    )
}

fn parsed(fixture: Fixture) -> (JoinReport, Vec<JoinedRow>) {
    let csv = fixture.csv();
    let mut rows = Vec::new();
    let report = join_files(
        &[FileInfo { folder: 0 }],
        JoinConfig::default(),
        |_| {
            CsvReader::new(
                [csv.as_bytes()].into_iter(),
                Columns::default(),
                TimeConfig {
                    date: Date::new(2026, 12, 3).unwrap(),
                    utc_offset_minutes: 0,
                },
            )
        },
        |row| rows.push(row),
    )
    .unwrap();
    assert_eq!(report.input.unparsed, 0);
    assert_eq!(report.input.sessions, 1);
    assert!(
        !rows.is_empty(),
        "the synthetic CSV must produce joined rows"
    );
    assert_eq!(report.input.rows, rows.len() as u64);
    (report, rows)
}

fn analyze(fixture: Fixture, config: LossConfig) -> LossReport {
    let (_, rows) = parsed(fixture);
    let mut analyzer = LossAnalyzer::new(config).unwrap();
    for row in rows {
        analyzer.push(row).unwrap();
    }
    let report = analyzer.finish();
    assert!(report.startup.is_empty());
    assert_eq!(report.losses.len(), 1, "{report:#?}");
    assert_eq!(report.totals.losses, 1);
    report
}

fn only_loss(report: &LossReport) -> &Loss {
    &report.losses[0]
}

#[test]
fn feature_loss_respects_inlier_and_both_camera_brightness_boundaries() {
    let fixture = Fixture {
        base_inlier: 60.0,
        pre_inlier: 30.0,
        pre_luma: [60.001; 2],
        ..Fixture::default()
    };
    let report = analyze(fixture, LossConfig::default());
    let loss = only_loss(&report);
    assert_eq!(loss.kind, Kind::VisualFeatures);
    assert_eq!(loss.checks["visual_features"], Some(true));
    assert_eq!(loss.reason.base_inlier, Some(60.0));
    assert_eq!(loss.reason.pre_inlier, Some(30.0));
    assert!(loss.reason.dark_checked);

    for outside in [
        Fixture {
            base_inlier: 59.999,
            ..fixture
        },
        Fixture {
            pre_inlier: 30.001,
            ..fixture
        },
        Fixture {
            pre_luma: [60.0, 60.001],
            ..fixture
        },
        Fixture {
            pre_luma: [60.001, 60.0],
            ..fixture
        },
    ] {
        let report = analyze(outside, LossConfig::default());
        let loss = only_loss(&report);
        assert_eq!(loss.kind, Kind::Unknown, "{loss:#?}");
        assert_eq!(loss.checks["visual_features"], Some(false));
    }
}

#[test]
fn windows_use_the_median_including_the_middle_pair_of_an_even_sample_count() {
    let report = analyze(
        Fixture {
            pre_inlier: 50.0,
            pre_split_inlier: Some((125, 10.0)),
            ..Fixture::default()
        },
        LossConfig::default(),
    );
    let loss = only_loss(&report);
    assert_eq!(loss.values.pre.as_ref().unwrap().rows, 250);
    assert_eq!(
        loss.values.pre.as_ref().unwrap().get(Column::Inlier),
        Some(30.0)
    );
    assert_eq!(loss.reason.pre_inlier, Some(30.0));
    assert_eq!(loss.kind, Kind::VisualFeatures);

    let report = analyze(
        Fixture {
            pre_inlier: 30.0,
            pre_split_inlier: Some((20, 1_000.0)),
            ..Fixture::default()
        },
        LossConfig::default(),
    );
    assert_eq!(only_loss(&report).reason.pre_inlier, Some(30.0));
    assert_eq!(only_loss(&report).kind, Kind::VisualFeatures);
}

#[test]
fn darkness_includes_exact_luma_and_saturation_ratios() {
    let fixture = Fixture {
        pre_luma: [60.0; 2],
        pre_gain: [95.0; 2],
        include_exp: true,
        ..Fixture::default()
    };
    let report = analyze(fixture, LossConfig::default());
    let loss = only_loss(&report);
    assert_eq!(loss.kind, Kind::VisualDark);
    assert_eq!(loss.checks["visual_dark"], Some(true));
    for outside in [
        Fixture {
            pre_luma: [60.001, 60.0],
            ..fixture
        },
        Fixture {
            pre_luma: [60.0, 60.001],
            ..fixture
        },
        Fixture {
            pre_gain: [94.999, 95.0],
            ..fixture
        },
        Fixture {
            pre_gain: [95.0, 94.999],
            ..fixture
        },
    ] {
        let report = analyze(outside, LossConfig::default());
        let loss = only_loss(&report);
        assert_eq!(loss.kind, Kind::Unknown, "{loss:#?}");
        assert_eq!(loss.checks["visual_dark"], Some(false));
    }
}

#[test]
fn darkness_uses_future_session_gain_unless_an_explicit_limit_is_supplied() {
    let fixture = Fixture {
        pre_luma: [60.0; 2],
        pre_gain: [95.0; 2],
        future_gain: 200.0,
        include_exp: true,
        ..Fixture::default()
    };
    let report = analyze(fixture, LossConfig::default());
    assert_eq!(only_loss(&report).kind, Kind::Unknown);
    assert_eq!(only_loss(&report).checks["visual_dark"], Some(false));
    let report = analyze(
        fixture,
        LossConfig {
            dark_gain_max: Some(100.0),
            ..LossConfig::default()
        },
    );
    assert_eq!(only_loss(&report).kind, Kind::VisualDark);
}

#[test]
fn unsaturated_gain_does_not_disprove_darkness_when_exposure_is_missing() {
    let fixture = Fixture {
        pre_luma: [60.0; 2],
        pre_gain: [50.0; 2],
        ..Fixture::default()
    };
    let report = analyze(fixture, LossConfig::default());
    let loss = only_loss(&report);
    assert_eq!(loss.kind, Kind::Unknown);
    assert_eq!(loss.checks["visual_dark"], None);
    assert!(!loss.unchecked["visual_dark"].is_empty());
    assert_eq!(loss.checks["visual_features"], Some(false));

    let report = analyze(
        Fixture {
            include_exp: true,
            ..fixture
        },
        LossConfig::default(),
    );
    assert_eq!(only_loss(&report).kind, Kind::Unknown);
    assert_eq!(only_loss(&report).checks["visual_dark"], Some(false));
}

#[test]
fn missing_optional_brightness_is_unchecked_and_does_not_block_feature_loss() {
    let fixture = Fixture {
        include_luma: false,
        ..Fixture::default()
    };
    let (input, _) = parsed(fixture);
    assert!(input.columns.missing.contains(&Column::Luma0));
    assert!(input.columns.missing.contains(&Column::Luma1));
    let report = analyze(fixture, LossConfig::default());
    let loss = only_loss(&report);
    assert_eq!(loss.kind, Kind::VisualFeatures);
    assert_eq!(loss.checks["visual_dark"], None);
    assert!(!loss.unchecked["visual_dark"].is_empty());
    assert_eq!(loss.checks["visual_features"], Some(true));
    assert!(!loss.reason.dark_checked);
}

#[test]
fn visual_subtypes_are_opt_in_and_use_inclusive_both_camera_fov_thresholds() {
    let fixture = Fixture {
        pre_fov: [50.0; 2],
        ..Fixture::default()
    };
    let report = analyze(fixture, LossConfig::default());
    assert_eq!(only_loss(&report).kind, Kind::VisualFeatures);
    for (fov, expected) in [
        ([80.0, 80.0], Kind::VisualBlocked),
        ([79.999, 80.0], Kind::VisualFeatures),
        ([80.0, 79.999], Kind::VisualFeatures),
        ([50.0, 50.0], Kind::VisualUnmapped),
        ([50.001, 50.0], Kind::VisualFeatures),
        ([50.0, 50.001], Kind::VisualFeatures),
    ] {
        let report = analyze(
            Fixture {
                pre_fov: fov,
                ..fixture
            },
            LossConfig {
                visual_split: true,
                ..LossConfig::default()
            },
        );
        assert_eq!(only_loss(&report).kind, expected, "FOV {fov:?}");
    }
    let report = analyze(
        Fixture {
            include_fov: false,
            ..fixture
        },
        LossConfig {
            visual_split: true,
            ..LossConfig::default()
        },
    );
    assert_eq!(only_loss(&report).kind, Kind::VisualFeatures);
}

#[test]
fn twenty_five_window_rows_are_sufficient_but_twenty_four_remain_unchecked() {
    let config = LossConfig {
        window_pre_s: 1.0,
        ..LossConfig::default()
    };
    let report = analyze(Fixture::default(), config.clone());
    let loss = only_loss(&report);
    assert_eq!(loss.values.pre.as_ref().unwrap().rows, 25);
    assert_eq!(loss.kind, Kind::VisualFeatures);
    let report = analyze(
        Fixture {
            omitted_pre_ms: Some(129_520),
            ..Fixture::default()
        },
        config,
    );
    let loss = only_loss(&report);
    assert_eq!(loss.kind, Kind::Unknown);
    assert!(loss.values.pre.is_none());
    assert_eq!(loss.checks["frame_gap"], Some(false));
    assert_eq!(loss.checks["visual_features"], None);
    assert!(!loss.unchecked["visual_features"].is_empty());
}

#[test]
fn drift_peak_last_distance_jump_and_relocalization_delta_are_reported() {
    for (peak, expected_drift) in [(0.999, false), (1.0, true)] {
        let report = analyze(
            Fixture {
                loss_peak_m: peak,
                loss_last_m: 0.2,
                recovery_m: 1.5,
                post_inlier: 30.0,
                ..Fixture::default()
            },
            LossConfig::default(),
        );
        let loss = only_loss(&report);
        assert_eq!(loss.kind, Kind::VisualFeatures);
        assert_eq!(loss.drift, Some(expected_drift));
        assert!((loss.drift_m.unwrap() - peak).abs() < 1e-12);
        assert!((loss.drift_end_m.unwrap() - 0.2).abs() < 1e-12);
        assert_eq!(
            loss.drift_max_at.unwrap().micros - loss.start.micros,
            400_000
        );
        assert_eq!(loss.drift_max_at.unwrap().base, loss.start.base);
        assert!((loss.jump_m.unwrap() - 1.5).abs() < 1e-12);
        assert_eq!(loss.weak_recovery, Some(true));
        assert_eq!(loss.post_inlier, Some(30.0));
        assert_eq!(loss.reason.reloc_success, Some(21.0));
    }
}

#[test]
fn weak_recovery_needs_enough_post_rows_and_includes_only_low_inliers() {
    for (post_inlier, post_rows, weak) in [
        (30.0, 25, Some(true)),
        (30.001, 25, Some(false)),
        (30.0, 24, None),
    ] {
        let report = analyze(
            Fixture {
                post_inlier,
                post_rows,
                ..Fixture::default()
            },
            LossConfig::default(),
        );
        let loss = only_loss(&report);
        assert_eq!(
            loss.weak_recovery, weak,
            "{post_inlier}, {post_rows}: {loss:#?}"
        );
        if post_rows == 24 {
            assert_eq!(loss.post_inlier, None);
        } else {
            assert_eq!(loss.post_inlier, Some(post_inlier));
        }
    }
}
