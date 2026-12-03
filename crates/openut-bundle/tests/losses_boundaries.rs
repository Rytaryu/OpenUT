//! Loss, startup, frame-gap and chain boundaries exercised through the CSV reader.

use openut_bundle::join::{FileInfo, JoinConfig, JoinedRow, join_files};
use openut_bundle::{Columns, CsvReader, Date, TimeConfig};

const HEADER: &str = "SYS_ENQTS,pose_tracking_status,IMU_pose_x,IMU_pose_y,IMU_pose_z,inlier,RelocTime,reloc_rejected";

fn row(at_us: i64, status: u32, inlier: f64) -> String {
    format!(
        "{}.{:06},{status},0,0,0,{inlier},0,0",
        at_us / 1_000_000,
        at_us % 1_000_000,
    )
}

fn csv(rows: &[String]) -> String {
    format!("{HEADER}\n{}\n", rows.join("\n"))
}

fn joined(files: &[String]) -> Vec<JoinedRow> {
    let mut rows = Vec::new();
    let info = vec![FileInfo { folder: 1 }; files.len()];
    let result = join_files(
        &info,
        JoinConfig {
            one_boot: true,
            ..JoinConfig::default()
        },
        |index| {
            CsvReader::new(
                files[index].as_bytes().chunks(17),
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
    assert_eq!(result.input.unparsed, 0);
    assert_eq!(result.input.duplicate, 0);
    assert_eq!(result.input.sessions, 1);
    rows
}

fn single_frame_files(gap_us: i64, split_file: bool) -> Vec<String> {
    // The recorded file rotation: the gap's earlier endpoint is before t0 - 1s.
    let previous = row(48_674_000, 200, 80.0);
    let loss_at = 48_674_000 + gap_us;
    let lost = row(loss_at, 301, 5.0);
    let recovered = row(loss_at + 39_000, 200, 80.0);
    if split_file {
        vec![csv(&[previous]), csv(&[lost, recovered])]
    } else {
        vec![csv(&[previous, lost, recovered])]
    }
}

fn chain_rows(tracked_gap_us: i64, inlier: f64) -> Vec<String> {
    // First loss is frame_gap; the next has uninterrupted preceding rows and
    // stationary poses, so its standalone classification is unknown.
    let first_end = 1_100_000;
    let second_start = first_end + tracked_gap_us;
    let mut rows = vec![row(0, 200, 80.0), row(1_060_000, 301, 5.0)];
    let mut at = first_end;
    while at < second_start {
        rows.push(row(at, 200, inlier));
        at += 40_000;
    }
    rows.push(row(second_start, 201, 5.0));
    rows.push(row(second_start + 40_000, 301, 5.0));
    rows.push(row(second_start + 80_000, 200, 80.0));
    rows
}

fn analyze(files: &[String]) -> openut_bundle::loss::LossReport {
    let mut analyzer =
        openut_bundle::loss::LossAnalyzer::new(openut_bundle::loss::LossConfig::default()).unwrap();
    for row in joined(files) {
        analyzer.push(row).unwrap();
    }
    analyzer.finish()
}

fn close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() <= 1e-9, "{actual} != {expected}");
}

#[test]
fn only_status_200_is_tracked_and_recovery_timestamp_ends_a_loss() {
    let report = analyze(&[csv(&[
        row(0, 200, 80.0),
        row(40_000, 201, 5.0),
        row(80_000, 301, 5.0),
        row(120_000, 200, 80.0),
        row(160_000, 200, 80.0),
        row(200_000, 999, 5.0),
        row(280_000, 301, 5.0),
        row(320_000, 201, 5.0),
    ])]);
    assert!(report.startup.is_empty());
    assert_eq!(report.losses.len(), 2);
    let first = &report.losses[0];
    assert_eq!(first.start.micros, 40_000);
    assert_eq!(first.end.micros, 120_000);
    assert_eq!(first.frames, 2);
    assert!(!first.unfinished);
    close(first.duration_s, 0.08);
    let unfinished = &report.losses[1];
    assert_eq!(unfinished.start.micros, 200_000);
    assert_eq!(unfinished.end.micros, 320_000);
    assert_eq!(unfinished.frames, 3);
    assert!(unfinished.unfinished);
    close(unfinished.duration_s, 0.12);
    close(report.totals.lost_s, 0.20);
    assert_eq!(report.totals.losses, 2);
}

#[test]
fn initial_nontracking_rows_are_startup_and_keep_numeric_evidence() {
    let mut rows = Vec::new();
    for index in 0..26 {
        let at = index * 40_000;
        let status = if index == 0 {
            300
        } else if index == 1 {
            201
        } else {
            301
        };
        let inlier = if index < 13 { 20.0 } else { 40.0 };
        let reloc_time = if index == 4 { 9 } else { 2 };
        let rejected = if index == 8 { 21 } else { 3 };
        rows.push(format!(
            "{}.{:06},{status},0,0,0,{inlier},{reloc_time},{rejected}",
            at / 1_000_000,
            at % 1_000_000,
        ));
    }
    rows.push(row(1_040_000, 200, 80.0));
    rows.push(row(1_080_000, 301, 5.0));
    rows.push(row(1_120_000, 200, 80.0));
    let report = analyze(&[csv(&rows)]);
    assert_eq!(report.startup.len(), 1);
    let startup = &report.startup[0];
    assert_eq!(startup.session, 1);
    assert_eq!(startup.start.micros, 0);
    assert_eq!(startup.end.micros, 1_040_000);
    close(startup.duration_s, 1.04);
    assert!(!startup.unfinished);
    assert_eq!(startup.reloc_time_max, Some(9.0));
    assert_eq!(startup.reloc_rejected_max, Some(21.0));
    assert_eq!(startup.inlier, Some(30.0));
    assert_eq!(report.losses.len(), 1);
    assert_eq!(report.losses[0].frames, 1);
    close(report.losses[0].duration_s, 0.04);
    close(report.totals.lost_s, 0.04);
    assert_eq!(report.totals.losses, 1);
}

#[test]
fn session_without_any_tracked_row_is_one_unfinished_startup() {
    let report = analyze(&[csv(&[
        row(0, 300, 5.0),
        row(40_000, 201, 7.0),
        row(80_000, 301, 9.0),
    ])]);
    assert_eq!(report.startup.len(), 1);
    let startup = &report.startup[0];
    assert!(startup.unfinished);
    assert_eq!(startup.start.micros, 0);
    assert_eq!(startup.end.micros, 80_000);
    close(startup.duration_s, 0.08);
    assert!(report.losses.is_empty());
    assert!(report.chains.is_empty());
    assert_eq!(report.totals.losses, 0);
    close(report.totals.lost_s, 0.0);
}

#[test]
fn recording_rotation_keeps_one_short_loss_and_the_complete_gap() {
    use openut_bundle::loss::Kind;
    for split_file in [false, true] {
        let report = analyze(&single_frame_files(1_060_000, split_file));
        assert_eq!(report.losses.len(), 1);
        let loss = &report.losses[0];
        assert_eq!(loss.start.micros, 49_734_000);
        assert_eq!(loss.end.micros, 49_773_000);
        assert_eq!(loss.frames, 1);
        assert!(!loss.unfinished);
        assert_eq!(loss.kind, Kind::FrameGap);
        close(loss.duration_s, 0.039);
        close(loss.reason.gap_s.unwrap(), 1.06);
        assert_eq!(loss.reason.rotation, Some(split_file));
        close(report.totals.lost_s, 0.039);
    }
}

#[test]
fn frame_gap_threshold_is_strictly_above_three_tenths() {
    use openut_bundle::loss::Kind;
    for (gap_us, expected) in [
        (299_999, Kind::Unknown),
        (300_000, Kind::Unknown),
        (300_001, Kind::FrameGap),
        (310_000, Kind::FrameGap),
    ] {
        let report = analyze(&single_frame_files(gap_us, false));
        let loss = &report.losses[0];
        assert_eq!(loss.kind, expected, "gap={gap_us}");
        assert_eq!(
            loss.checks.get("frame_gap"),
            Some(&Some(expected == Kind::FrameGap))
        );
    }
}

#[test]
fn first_gap_later_than_half_a_second_after_loss_is_not_frame_gap() {
    use openut_bundle::loss::Kind;
    let mut rows = vec![row(9_960_000, 200, 80.0)];
    for at in [
        10_000_000, 10_040_000, 10_080_000, 10_120_000, 10_160_000, 10_200_000, 10_600_000,
        10_640_000,
    ] {
        rows.push(row(at, 301, 5.0));
    }
    rows.push(row(10_680_000, 200, 80.0));
    let report = analyze(&[csv(&rows)]);
    assert_eq!(report.losses.len(), 1);
    assert_eq!(report.losses[0].kind, Kind::Unknown);
    assert_eq!(report.losses[0].checks.get("frame_gap"), Some(&Some(false)));
}

#[test]
fn frame_gap_window_includes_its_endpoints_and_uses_the_largest_pair() {
    use openut_bundle::loss::Kind;
    // Both 9.0 == t0 - 1 and 10.5 == t0 + .5 are included. The .50s
    // gap spans files, whereas the smaller .34s gap is within one file.
    let first_file = csv(&[row(8_500_000, 200, 80.0)]);
    let mut second_rows = Vec::new();
    let mut at = 9_000_000;
    while at < 10_000_000 {
        second_rows.push(row(at, 200, 80.0));
        at += 40_000;
    }
    for at in [
        10_000_000, 10_040_000, 10_080_000, 10_120_000, 10_160_000, 10_500_000,
    ] {
        second_rows.push(row(at, 301, 5.0));
    }
    second_rows.push(row(10_540_000, 200, 80.0));
    let report = analyze(&[first_file, csv(&second_rows)]);
    let loss = &report.losses[0];
    assert_eq!(loss.kind, Kind::FrameGap);
    close(loss.reason.gap_s.unwrap(), 0.5);
    assert_eq!(loss.reason.rotation, Some(true));

    // With the earlier endpoint pair removed, the upper boundary alone
    // still qualifies; its rotation evidence must not come from the old pair.
    let report = analyze(&[csv(&second_rows)]);
    let loss = &report.losses[0];
    assert_eq!(loss.kind, Kind::FrameGap);
    close(loss.reason.gap_s.unwrap(), 0.34);
    assert_eq!(loss.reason.rotation, Some(false));
}

#[test]
fn good_tracking_for_29_seconds_keeps_the_chain_but_30_and_31_break_it() {
    use openut_bundle::loss::Kind;
    for (gap_us, same_chain) in [(29_000_000, true), (30_000_000, false), (31_000_000, false)] {
        let report = analyze(&[csv(&chain_rows(gap_us, 80.0))]);
        assert_eq!(report.losses.len(), 2);
        let (first, second) = (&report.losses[0], &report.losses[1]);
        assert_eq!(first.kind, Kind::FrameGap);
        assert!(!first.in_chain);
        assert_eq!(second.in_chain, same_chain);
        assert_eq!(first.chain == second.chain, same_chain);
        assert_eq!(
            second.kind,
            if same_chain {
                Kind::FrameGap
            } else {
                Kind::Unknown
            }
        );
        assert_eq!(report.chains.len(), if same_chain { 1 } else { 2 });
        close(report.totals.lost_s, 0.12);
        let sum: f64 = report.chains.iter().map(|chain| chain.lost_s).sum();
        close(sum, 0.12);
        if same_chain {
            assert_eq!(report.chains[0].id, first.id);
            assert_eq!(report.chains[0].losses, 2);
            assert_eq!(report.chains[0].kind, Kind::FrameGap);
            close(report.chains[0].lost_s, 0.12);
            assert!(report.chains[0].end.micros - report.chains[0].start.micros > 29_000_000);
        }
    }
}

#[test]
fn weak_tracking_still_splits_chain_at_the_strict_120_second_gap() {
    use openut_bundle::loss::Kind;
    for (gap_us, same_chain) in [(119_960_000, true), (120_000_000, false)] {
        let report = analyze(&[csv(&chain_rows(gap_us, 10.0))]);
        assert_eq!(report.losses.len(), 2);
        assert_eq!(report.losses[1].in_chain, same_chain);
        assert_eq!(report.losses[0].chain == report.losses[1].chain, same_chain);
        assert_eq!(
            report.losses[1].kind,
            if same_chain {
                Kind::FrameGap
            } else {
                Kind::Unknown
            }
        );
        assert_eq!(report.chains.len(), if same_chain { 1 } else { 2 });
        close(report.totals.lost_s, 0.12);
    }
}
