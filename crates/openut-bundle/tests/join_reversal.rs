use openut_bundle::join::{FileInfo, JoinConfig, JoinError, join_files};
use openut_bundle::{Columns, CsvReader, TimeConfig};

const HEADER: &str = "SYS_ENQTS,pose_tracking_status,IMU_pose_x,IMU_pose_y,IMU_pose_z,inlier";

fn csv(times: &[&str]) -> String {
    let rows = times
        .iter()
        .enumerate()
        .map(|(index, time)| format!("{time},200,{},2000,3000,80", index * 1000))
        .collect::<Vec<_>>()
        .join("\n");
    format!("{HEADER}\n{rows}\n")
}

#[test]
fn a_small_reversal_before_the_first_timestamp_is_discarded_on_both_passes() {
    for times in [
        ["10", "9.5", "10.5"],
        [
            "2026-12-03 01:00:10.000",
            "2026-12-03 01:00:09.500",
            "2026-12-03 01:00:10.500",
        ],
    ] {
        let input = csv(&times);
        let mut output = Vec::new();
        let report = join_files(
            &[FileInfo { folder: 0 }],
            JoinConfig::default(),
            |_| {
                CsvReader::new(
                    [input.as_bytes()].into_iter(),
                    Columns::default(),
                    TimeConfig::default(),
                )
            },
            |row| output.push(row),
        )
        .unwrap();
        assert_eq!(report.input.rows, 3);
        assert_eq!(report.input.out_of_order, 1);
        assert_eq!(report.input.sessions, 1);
        assert_eq!(output.len(), 2);
        assert_eq!(
            output[1].row.time.micros - output[0].row.time.micros,
            500_000
        );
    }
}

#[test]
fn a_changed_source_still_rejects_timestamps_outside_the_scanned_range() {
    let scanned = csv(&["10", "9.5", "10.5"]);
    for changed in [
        csv(&["9", "9.5", "10.5"]),
        csv(&["10", "9.5", "11"]),
        csv(&["10", "9", "10.5"]),
        csv(&["10", "5", "10.5"]),
    ] {
        let mut reads = 0;
        let error = join_files(
            &[FileInfo { folder: 0 }],
            JoinConfig::default(),
            |_| {
                reads += 1;
                let input = if reads == 1 { &scanned } else { &changed };
                CsvReader::new(
                    [input.as_bytes()].into_iter(),
                    Columns::default(),
                    TimeConfig::default(),
                )
            },
            |_| {},
        )
        .unwrap_err();
        assert!(matches!(error, JoinError::SourceChanged { file: 0 }));
    }
}
