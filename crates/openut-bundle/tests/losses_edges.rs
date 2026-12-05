use openut_bundle::join::{FileInfo, JoinConfig, join_files};
use openut_bundle::loss::{Kind, LossAnalyzer, LossConfig, LossReport};
use openut_bundle::{Column, Columns, CsvReader, Date, TimeConfig, Unit};

fn analyze(csv: &str, config: LossConfig, columns: Columns) -> LossReport {
    let mut analyzer = LossAnalyzer::new(config).unwrap();
    let joined = join_files(
        &[FileInfo { folder: 0 }],
        JoinConfig {
            one_boot: true,
            ..JoinConfig::default()
        },
        |_| {
            CsvReader::new(
                [csv.as_bytes()].into_iter(),
                columns.clone(),
                TimeConfig {
                    date: Date::new(2026, 12, 3).unwrap(),
                    utc_offset_minutes: 0,
                },
            )
        },
        |row| analyzer.push(row).unwrap(),
    )
    .unwrap();
    assert_eq!(joined.input.unparsed, 0);
    assert!(joined.input.rows > 0);
    assert_eq!(joined.input.sessions, 1);
    analyzer.finish()
}

#[test]
fn finite_large_radian_endpoints_do_not_overflow_the_turn_check() {
    let mut csv = "SYS_ENQTS,pose_tracking_status,IMU_pose_x,IMU_pose_y,IMU_pose_z,inlier,IMU_Yaw,IMU_Pitch,IMU_Roll\n".to_owned();
    let bins = [0.10, 0.12, 0.13, 0.14, 0.15, 0.16, 0.17, 0.22];
    for ms in (0..=150_040_i64).step_by(40) {
        let position: f64 = bins
            .into_iter()
            .enumerate()
            .map(|(index, distance)| {
                let fraction = ((ms - 146_000 - index as i64 * 500) as f64 / 500.0).clamp(0.0, 1.0);
                distance * fraction
            })
            .sum();
        let status = if ms == 150_000 { 301 } else { 200 };
        let yaw = if ms < 149_960 { "-1e308" } else { "1e308" };
        csv.push_str(&format!(
            "{}.{:03},{status},{},0,0,80,{yaw},0,0\n",
            ms / 1_000,
            ms % 1_000,
            position * 1_000.0,
        ));
    }
    let mut columns = Columns::default();
    columns.set_unit(Column::ImuRot, Unit::Radians).unwrap();
    let report = analyze(
        &csv,
        LossConfig {
            runaway_max_turn_deg: Some(30.0),
            ..LossConfig::default()
        },
        columns.clone(),
    );
    assert_eq!(report.losses.len(), 1);
    assert_eq!(report.losses[0].checks["runaway"], Some(false));
    assert!(report.losses[0].runaway.is_none());

    // The modulo angle remains usable when it is within the configured limit;
    // rejecting all large finite orientations would also be incorrect.
    let report = analyze(
        &csv,
        LossConfig {
            runaway_max_turn_deg: Some(180.0),
            ..LossConfig::default()
        },
        columns,
    );
    assert_eq!(report.losses[0].kind, Kind::Runaway);
    let turn = report.losses[0].runaway.as_ref().unwrap().turn_deg.unwrap();
    assert!(turn.is_finite());
    assert!((30.0..=180.0).contains(&turn));
}

#[test]
fn relocation_counter_overflow_is_unknown_while_finite_resets_clamp_to_zero() {
    for (first, last, expected) in [
        ("-1e308", "1e308", None),
        ("1e308", "-1e308", None),
        ("10", "3", Some(0.0)),
        ("3", "10", Some(7.0)),
    ] {
        let csv = format!(
            "SYS_ENQTS,pose_tracking_status,IMU_pose_x,IMU_pose_y,IMU_pose_z,inlier,reloc_success_total\n0.000,200,0,0,0,80,{first}\n0.040,301,0,0,0,5,{last}\n0.080,200,0,0,0,80,{last}\n"
        );
        let report = analyze(&csv, LossConfig::default(), Columns::default());
        assert_eq!(report.losses.len(), 1);
        let loss = &report.losses[0];
        assert_eq!(loss.reason.reloc_success, expected);
        assert_eq!(
            loss.unchecked.contains_key("reloc_success"),
            expected.is_none()
        );
    }
}

#[test]
fn frame_gap_keeps_the_previous_endpoint_beyond_short_analysis_windows() {
    let csv = "SYS_ENQTS,pose_tracking_status,IMU_pose_x,IMU_pose_y,IMU_pose_z,inlier\n0.000,200,0,0,0,80\n2.000,301,0,0,0,5\n2.040,200,0,0,0,80\n";
    let report = analyze(
        csv,
        LossConfig {
            window_base_start_s: 1.0,
            window_base_end_s: 0.5,
            window_pre_s: 1.0,
            runaway_window_s: 1.0,
            ..LossConfig::default()
        },
        Columns::default(),
    );
    assert_eq!(report.losses.len(), 1);
    assert_eq!(report.losses[0].kind, Kind::FrameGap);
    assert_eq!(report.losses[0].reason.gap_s, Some(2.0));
    assert_eq!(report.losses[0].reason.rotation, Some(false));
}
