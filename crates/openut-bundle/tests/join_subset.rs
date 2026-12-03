use openut_bundle::join::{FileInfo, JoinConfig, join_files};
use openut_bundle::{Columns, CsvReader, Date, TimeConfig};

const HEADER: &str = "SYS_ENQTS,pose_tracking_status,IMU_pose_x,IMU_pose_y,IMU_pose_z,inlier";

fn csv(rows: &[(u8, u32)]) -> String {
    let lines = rows
        .iter()
        .map(|(second, status)| {
            format!("2026-12-03 01:00:{second:02}.000,{status},1000,2000,3000,80")
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!("{HEADER}\n{lines}\n")
}

#[test]
fn a_subset_copy_starting_at_a_known_restart_belongs_to_the_new_boot() {
    let full = csv(&[(0, 200), (5, 300), (6, 300), (7, 200)]);
    let subset = csv(&[(5, 300), (6, 300), (7, 200)]);
    for contents in [
        [full.clone(), subset.clone()],
        [subset.clone(), full.clone()],
    ] {
        let mut output = Vec::new();
        let report = join_files(
            &[FileInfo { folder: 0 }; 2],
            JoinConfig::default(),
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
        )
        .unwrap();
        assert_eq!(report.input.rows, 7);
        assert_eq!(report.input.sessions, 2);
        assert_eq!(report.input.boots_by_status, 1);
        assert_eq!(
            report.input.duplicate, 3,
            "the new-boot subset must be compared with that boot"
        );
        assert_eq!(output.len(), 4);
        assert_eq!(
            output
                .iter()
                .map(|row| (row.session, row.row.status()))
                .collect::<Vec<_>>(),
            [(1, 200), (2, 300), (2, 300), (2, 200)]
        );
    }
}

#[test]
fn a_subset_that_matches_two_same_time_boots_is_rejected_without_discarding_rows() {
    let full = csv(&[(1, 300), (1, 200), (1, 300), (1, 200)]);
    let subset = csv(&[(1, 300), (1, 200)]);
    for contents in [[full.clone(), subset.clone()], [subset, full]] {
        let mut output = Vec::new();
        let error = join_files(
            &[FileInfo { folder: 0 }; 2],
            JoinConfig::default(),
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
        )
        .unwrap_err();
        assert!(matches!(
            error,
            openut_bundle::join::JoinError::AmbiguousBoot { .. }
        ));
        assert!(
            output.is_empty(),
            "no boot was selected without sufficient evidence"
        );
        assert!(error.to_string().contains("ambiguous boot"));
    }
}
