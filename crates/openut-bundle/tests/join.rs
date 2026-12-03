use openut_bundle::join::{FileInfo, JoinConfig, JoinError, JoinReport, JoinedRow, join_files};
use openut_bundle::{Column, Columns, CsvReader, Date, TimeBase, TimeConfig};

const HEADER: &str = "SYS_ENQTS,pose_tracking_status,IMU_pose_x,IMU_pose_y,IMU_pose_z,inlier";

#[test]
fn a_status_restart_can_reset_absolute_time_without_conflicting_with_the_previous_boot() {
    let input = csv(&[
        abs_row(0, 200, "10"),
        abs_row(10_000, 200, "20"),
        abs_row(5_000, 300, "30"),
        abs_row(6_000, 300, "40"),
    ]);
    let previous_boot = csv(&[abs_row(0, 200, "10"), abs_row(10_000, 200, "20")]);
    for contents in [vec![input.clone()], vec![input, previous_boot]] {
        let (result, output) = join(&contents, &vec![0; contents.len()], JoinConfig::default());
        let report = result.unwrap();
        assert_eq!(report.input.sessions, 2);
        assert_eq!(report.input.boots_by_status, 1);
        assert_eq!(output.len(), 4);
        assert_eq!(
            report.input.duplicate,
            if contents.len() == 2 { 2 } else { 0 }
        );
        assert_eq!(
            output.iter().map(|row| row.session).collect::<Vec<_>>(),
            [1, 1, 2, 2]
        );
    }

    // A clock reversal alone cannot identify two absolute-time boots; the
    // inconsistent overlap still needs to be rejected rather than discarded.
    let ambiguous = csv(&[
        abs_row(0, 200, "10"),
        abs_row(10_000, 200, "20"),
        abs_row(5_000, 200, "30"),
        abs_row(6_000, 200, "40"),
    ]);
    assert!(join(&[ambiguous], &[0], JoinConfig::default()).0.is_err());
}

fn csv(lines: &[String]) -> String {
    format!("{HEADER}\n{}\n", lines.join("\n"))
}

fn row(time: &str, status: u32, x: &str, inlier: &str) -> String {
    format!("{time},{status},{x},2500,-750,{inlier}")
}

fn absolute(millis: i64) -> String {
    let seconds = millis / 1_000;
    format!(
        "2026-12-03 01:{:02}:{:02}.{:03}",
        seconds / 60,
        seconds % 60,
        millis % 1_000,
    )
}

fn abs_row(millis: i64, status: u32, x: &str) -> String {
    row(&absolute(millis), status, x, "81")
}

fn join(
    contents: &[String],
    folders: &[u32],
    config: JoinConfig,
) -> (Result<JoinReport, JoinError>, Vec<JoinedRow>) {
    assert_eq!(contents.len(), folders.len());
    let files: Vec<_> = folders.iter().map(|&folder| FileInfo { folder }).collect();
    let mut output = Vec::new();
    let report = join_files(
        &files,
        config,
        |index| {
            CsvReader::new(
                [contents[index].as_bytes()].into_iter(),
                Columns::default(),
                TimeConfig {
                    date: Date::new(2026, 12, 3).unwrap(),
                    utc_offset_minutes: 0,
                },
            )
        },
        |row| output.push(row),
    );
    (report, output)
}

fn conflict(contents: &[String], logical: Option<&str>) -> String {
    let (result, _) = join(contents, &vec![0; contents.len()], JoinConfig::default());
    let text = result
        .expect_err("different overlapping records must be rejected")
        .to_string();
    if let Some(logical) = logical {
        assert!(
            text.contains(logical),
            "missing logical column {logical}: {text}"
        );
    }
    assert!(
        text.contains("time") || text.contains("時刻") || text.contains(" us"),
        "missing conflict time: {text}"
    );
    assert!(
        text.contains("file") || text.contains("ファイル"),
        "missing file number: {text}"
    );
    assert!(
        text.contains("line") || text.contains("行"),
        "missing line number: {text}"
    );
    for private in [
        "11.23456789",
        "12345.678901",
        "tracking_log",
        "private-folder",
    ] {
        assert!(
            !text.contains(private),
            "error exposed a field or folder: {text}"
        );
    }
    text
}

#[test]
fn absolute_files_are_joined_by_time_instead_of_input_order() {
    let early = csv(&[abs_row(0, 200, "10"), abs_row(1_000, 200, "20")]);
    let late = csv(&[abs_row(2_000, 200, "30"), abs_row(3_000, 200, "40")]);
    let (report, output) = join(&[late, early], &[7, 7], JoinConfig::default());
    let report = report.unwrap();
    assert_eq!(report.input.files, 2);
    assert_eq!(report.input.folders, 1);
    assert_eq!(report.input.rows, 4);
    assert_eq!(report.input.sessions, 1);
    assert_eq!(report.input.duplicate, 0);
    assert_eq!(output.len(), 4);
    assert_eq!(
        output.iter().map(|row| row.file).collect::<Vec<_>>(),
        [1, 1, 0, 0]
    );
    assert!(
        output
            .iter()
            .all(|row| row.row.time.base == TimeBase::Absolute)
    );
    assert!(output.iter().all(|row| row.session == output[0].session));
    let positions: Vec<_> = output
        .iter()
        .map(|row| row.row.vector(Column::ImuPos).unwrap()[0])
        .collect();
    assert_eq!(positions, [0.01, 0.02, 0.03, 0.04]);
    for rows in output.windows(2) {
        assert_eq!(rows[1].row.time.micros - rows[0].row.time.micros, 1_000_000);
    }
}

#[test]
fn exact_overlap_preserves_same_timestamp_order_and_multiplicity() {
    let a = abs_row(1_000, 200, "100");
    let b = abs_row(1_000, 301, "200");
    let c = abs_row(2_000, 200, "300");
    let first = csv(&[abs_row(0, 200, "0"), a.clone(), b.clone(), c.clone()]);
    let second = csv(&[a, b, c, abs_row(3_000, 200, "400")]);
    let (report, output) = join(&[second, first], &[1, 1], JoinConfig::default());
    let report = report.unwrap();
    assert_eq!(report.input.duplicate, 3);
    assert_eq!(report.input.sessions, 1);
    assert_eq!(output.len(), 5);
    assert_eq!(
        output
            .iter()
            .map(|row| row.row.status())
            .collect::<Vec<_>>(),
        [200, 200, 301, 200, 200]
    );
    assert_eq!(output[1].row.time, output[2].row.time);
    assert_ne!(
        output[1].row.vector(Column::ImuPos),
        output[2].row.vector(Column::ImuPos)
    );
}

#[test]
fn overlapping_ranges_reject_a_missing_timestamp_or_changed_multiplicity() {
    let complete = csv(&[
        abs_row(0, 200, "0"),
        abs_row(1_000, 200, "0"),
        abs_row(2_000, 200, "0"),
    ]);
    let missing = csv(&[abs_row(0, 200, "0"), abs_row(2_000, 200, "0")]);
    conflict(&[complete.clone(), missing], None);
    let repeated = csv(&[
        abs_row(0, 200, "0"),
        abs_row(1_000, 200, "0"),
        abs_row(1_000, 200, "0"),
        abs_row(2_000, 200, "0"),
    ]);
    conflict(&[complete, repeated], None);
}

#[test]
fn overlapping_status_inlier_and_position_conflicts_name_fields_without_values() {
    for (logical, left, right) in [
        (
            "status",
            row(&absolute(1_000), 200, "12345.678901", "81"),
            row(&absolute(1_000), 301, "12345.678901", "81"),
        ),
        (
            "inlier",
            row(&absolute(1_000), 200, "12345.678901", "81"),
            row(&absolute(1_000), 200, "12345.678901", "27"),
        ),
        (
            "imu_pos",
            row(&absolute(1_000), 200, "11.23456789", "81"),
            row(&absolute(1_000), 200, "12345.678901", "81"),
        ),
    ] {
        let common = abs_row(0, 200, "0");
        let text = conflict(
            &[csv(&[common.clone(), left]), csv(&[common, right])],
            Some(logical),
        );
        if logical == "status" {
            assert!(!text.contains("200"), "status value appeared: {text}");
            assert!(!text.contains("301"), "status value appeared: {text}");
        }
    }
}

#[test]
fn overlap_compares_trimmed_selected_field_text_including_unreadable_optional_values() {
    let time = absolute(0);
    let left = format!("{HEADER},FOV\n{time},200,100,2500,-750,81, not-a-number \n");
    let trimmed = format!("{HEADER},FOV\n {time} , 200 , 100 , 2500 , -750 , 81 ,not-a-number\n");
    let (report, output) = join(&[left.clone(), trimmed], &[0, 0], JoinConfig::default());
    assert_eq!(report.unwrap().input.duplicate, 1);
    assert_eq!(output.len(), 1);
    assert_eq!(output[0].row.number(Column::Fov), None);

    let different_invalid =
        format!("{HEADER},FOV\n{time},200,100,2500,-750,81,different-invalid\n");
    conflict(&[left.clone(), different_invalid], Some("fov"));
    let absent_optional = csv(&[row(&time, 200, "100", "81")]);
    conflict(&[left, absent_optional], Some("fov"));
    let numeric = csv(&[row(&time, 200, "100", "81")]);
    let equivalent_number = csv(&[row(&time, 200, "100", "81.0")]);
    conflict(&[numeric, equivalent_number], Some("inlier"));
}

#[test]
fn multiple_relative_files_require_one_boot_before_copy_deduplication() {
    let relative = csv(&[
        row("0", 200, "0", "81"),
        row("1", 200, "10", "81"),
        row("2", 200, "20", "81"),
    ]);
    let inputs = [relative.clone(), relative];
    let (report, output) = join(&inputs, &[0, 0], JoinConfig::default());
    assert!(report.is_err());
    assert!(
        output.is_empty(),
        "ambiguous relative files must not emit data"
    );
    let config = JoinConfig {
        one_boot: true,
        ..JoinConfig::default()
    };
    let (report, output) = join(&inputs, &[0, 0], config);
    let report = report.unwrap();
    assert_eq!(report.input.sessions, 1);
    assert_eq!(report.input.duplicate, 3);
    assert_eq!(output.len(), 3);
    assert!(
        output
            .iter()
            .all(|row| row.row.time.base == TimeBase::Relative)
    );
    assert_eq!(
        output
            .iter()
            .map(|row| row.row.time.micros)
            .collect::<Vec<_>>(),
        [0, 1_000_000, 2_000_000]
    );
}

#[test]
fn relative_clock_reset_in_one_file_keeps_both_boots() {
    let input = csv(&[
        row("0", 200, "0", "81"),
        row("1", 200, "10", "81"),
        row("2", 200, "20", "81"),
        row("0", 200, "30", "81"),
        row("1", 200, "40", "81"),
        row("2", 200, "50", "81"),
    ]);
    let (report, output) = join(&[input], &[0], JoinConfig::default());
    let report = report.unwrap();
    assert_eq!(report.input.sessions, 2);
    assert_eq!(report.input.duplicate, 0);
    assert_eq!(output.len(), 6);
    assert_eq!(
        output
            .iter()
            .map(|row| row.row.time.micros)
            .collect::<Vec<_>>(),
        [0, 1_000_000, 2_000_000, 0, 1_000_000, 2_000_000]
    );
    assert!(
        output[..3]
            .iter()
            .all(|row| row.session == output[0].session)
    );
    assert!(
        output[3..]
            .iter()
            .all(|row| row.session == output[3].session)
    );
    assert_ne!(output[0].session, output[3].session);
}

#[test]
fn small_backward_steps_are_discarded_and_equal_times_with_different_data_are_kept() {
    let input = csv(&[
        row("0", 200, "0", "81"),
        row("1", 200, "10", "81"),
        row("0.75", 200, "999", "81"),
        row("1", 301, "20", "81"),
        row("2", 200, "30", "81"),
    ]);
    let (report, output) = join(&[input], &[0], JoinConfig::default());
    let report = report.unwrap();
    assert_eq!(report.input.out_of_order, 1);
    assert_eq!(report.input.same_time, 1);
    assert_eq!(report.input.sessions, 1);
    assert_eq!(output.len(), 4);
    assert_eq!(output[1].row.time, output[2].row.time);
    assert_eq!(output[1].row.status(), 200);
    assert_eq!(output[2].row.status(), 301);
}

#[test]
fn long_gap_splits_but_the_configured_sixty_second_boundary_does_not() {
    for (gap_ms, sessions) in [(60_000, 1), (60_001, 2)] {
        let input = csv(&[abs_row(0, 200, "0"), abs_row(gap_ms, 200, "0")]);
        let (report, output) = join(&[input], &[0], JoinConfig::default());
        assert_eq!(report.unwrap().input.sessions, sessions);
        assert_eq!(output.len(), 2);
        assert_eq!(output[0].session == output[1].session, sessions == 1);
    }
}

#[test]
fn folder_boundary_starts_a_new_boot_even_with_a_thirty_five_second_gap() {
    let previous = csv(&[abs_row(0, 200, "0"), abs_row(47_000, 301, "0")]);
    let next = csv(&[abs_row(82_000, 300, "0"), abs_row(83_000, 200, "0")]);
    for (folders, sessions) in [([543_210, 987_650], 2), ([543_210, 543_210], 1)] {
        let (report, output) = join(
            &[next.clone(), previous.clone()],
            &folders,
            JoinConfig::default(),
        );
        let report = report.unwrap();
        assert_eq!(report.input.sessions, sessions);
        assert_eq!(report.input.folders, if sessions == 2 { 2 } else { 1 });
        assert_eq!(output.len(), 4);
        let formatted = format!("{report:?} {output:?}");
        assert!(!formatted.contains("543210"));
        assert!(!formatted.contains("987650"));
        assert!(!formatted.contains("tracking_log"));
    }
}

#[test]
fn status_three_hundred_starts_one_boot_after_tracking_but_not_initially_or_when_repeated() {
    for previous_status in [200, 301] {
        let statuses = [300, 300, previous_status, 300, 300, 200];
        let input = csv(&statuses
            .into_iter()
            .enumerate()
            .map(|(index, status)| abs_row(index as i64 * 1_000, status, "0"))
            .collect::<Vec<_>>());
        let (report, output) = join(&[input], &[0], JoinConfig::default());
        let report = report.unwrap();
        assert_eq!(report.input.sessions, 2);
        assert_eq!(report.input.boots_by_status, 1);
        assert_eq!(output.len(), 6);
        assert!(
            output[..3]
                .iter()
                .all(|row| row.session == output[0].session)
        );
        assert!(
            output[3..]
                .iter()
                .all(|row| row.session == output[3].session)
        );
        assert_ne!(output[0].session, output[3].session);
    }
}

#[test]
fn empty_inputs_are_counted_and_do_not_prevent_a_nonempty_file_from_being_read() {
    let contents = [
        String::new(),
        "\n\r\n  \n".to_owned(),
        csv(&[abs_row(0, 200, "0")]),
    ];
    let (report, output) = join(&contents, &[0, 0, 0], JoinConfig::default());
    let report = report.unwrap();
    assert_eq!(report.input.files, 3);
    assert_eq!(report.input.empty_files, 2);
    assert_eq!(report.input.sessions, 1);
    assert_eq!(output.len(), 1);
}

#[test]
fn rollover_files_with_one_second_gap_keep_one_session_without_duplicates() {
    let first = csv(&(0..100)
        .map(|index| abs_row(index * 40, 200, "0"))
        .collect::<Vec<_>>());
    let second_start_ms = 99 * 40 + 1_060;
    let second = csv(&(0..100)
        .map(|index| abs_row(second_start_ms + index * 40, 200, "0"))
        .collect::<Vec<_>>());
    let (report, output) = join(&[second, first], &[0, 0], JoinConfig::default());
    let report = report.unwrap();
    assert_eq!(report.input.sessions, 1);
    assert_eq!(report.input.duplicate, 0);
    assert_eq!(output.len(), 200);
    assert_eq!(
        output[100].row.time.micros - output[99].row.time.micros,
        1_060_000
    );
}

#[test]
fn backward_step_equal_to_one_second_starts_the_next_relative_boot() {
    let input = csv(&[
        row("0", 200, "0", "81"),
        row("1", 200, "10", "81"),
        row("0", 200, "20", "81"),
        row("1", 200, "30", "81"),
    ]);
    let (report, output) = join(&[input], &[0], JoinConfig::default());
    let report = report.unwrap();
    assert_eq!(report.input.sessions, 2);
    assert_eq!(report.input.out_of_order, 0);
    assert_eq!(output.len(), 4);
    assert_ne!(output[1].session, output[2].session);
}

#[test]
fn identical_times_in_different_folders_are_never_deduplicated() {
    let contents = csv(&[abs_row(0, 200, "0"), abs_row(1_000, 200, "0")]);
    let (report, output) = join(
        &[contents.clone(), contents],
        &[11, 22],
        JoinConfig::default(),
    );
    let report = report.unwrap();
    assert_eq!(report.input.sessions, 2);
    assert_eq!(report.input.duplicate, 0);
    assert_eq!(output.len(), 4);
    assert_ne!(output[0].session, output[2].session);
}

#[test]
fn an_absolute_status_restart_at_the_previous_timestamp_keeps_both_rows() {
    let input = csv(&[
        abs_row(0, 300, "0"),
        abs_row(1_000, 200, "10"),
        abs_row(1_000, 300, "20"),
    ]);
    let (report, output) = join(&[input], &[0], JoinConfig::default());
    let report = report.unwrap();
    assert_eq!(report.input.sessions, 2);
    assert_eq!(report.input.rows, 3);
    assert_eq!(report.input.boots_by_status, 1);
    assert_eq!(report.input.same_time, 1);
    assert_eq!(output.len(), 3);
    assert_eq!(output[0].session, output[1].session);
    assert_ne!(output[1].session, output[2].session);
    assert_eq!(output[1].row.time, output[2].row.time);
    assert_eq!(
        output
            .iter()
            .map(|row| row.row.status())
            .collect::<Vec<_>>(),
        [300, 200, 300]
    );
}

#[test]
fn repeated_absolute_restarts_with_one_timestamp_preserve_file_line_order() {
    let input = csv(&[
        abs_row(1_000, 200, "0"),
        abs_row(1_000, 300, "10"),
        abs_row(1_000, 200, "20"),
        abs_row(1_000, 300, "30"),
    ]);
    let (report, output) = join(&[input], &[0], JoinConfig::default());
    let report = report.unwrap();
    assert_eq!(report.input.sessions, 3);
    assert_eq!(report.input.rows, 4);
    assert_eq!(report.input.boots_by_status, 2);
    assert_eq!(report.input.same_time, 3);
    assert_eq!(output.len(), 4);
    assert!(output.iter().all(|row| row.row.time == output[0].row.time));
    assert_ne!(output[0].session, output[1].session);
    assert_eq!(output[1].session, output[2].session);
    assert_ne!(output[2].session, output[3].session);
    assert_ne!(output[0].session, output[3].session);
    assert_eq!(
        output
            .iter()
            .map(|row| row.row.status())
            .collect::<Vec<_>>(),
        [200, 300, 200, 300]
    );
}

#[test]
fn copies_of_an_absolute_same_time_restart_are_deduplicated_within_each_boot() {
    let input = csv(&[
        abs_row(0, 300, "0"),
        abs_row(1_000, 200, "10"),
        abs_row(1_000, 300, "20"),
    ]);
    let (report, output) = join(&[input.clone(), input], &[0, 0], JoinConfig::default());
    let report = report.unwrap();
    assert_eq!(report.input.sessions, 2);
    assert_eq!(report.input.rows, 6);
    assert_eq!(report.input.duplicate, 3);
    assert_eq!(report.input.boots_by_status, 1);
    assert_eq!(output.len(), 3);
    assert_eq!(output[0].session, output[1].session);
    assert_ne!(output[1].session, output[2].session);
    assert_eq!(
        output
            .iter()
            .map(|row| row.row.status())
            .collect::<Vec<_>>(),
        [300, 200, 300]
    );
}
