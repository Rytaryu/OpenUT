//! Crash evidence is replayed with normal CSV loss/session/chain analysis.

use openut_bundle::join::{FileInfo, JoinConfig, JoinedRow, join_files};
use openut_bundle::loss::{Kind, LossAnalyzer, LossConfig, LossReport};
use openut_bundle::tombstone::{CrashRecord, Precision, Source, Tombstones};
use openut_bundle::{Columns, CsvReader, Date, TimeConfig, TimeParser, Timestamp};

const HEADER: &str = "SYS_ENQTS,pose_tracking_status,IMU_pose_x,IMU_pose_y,IMU_pose_z,inlier";

fn time_config() -> TimeConfig {
    TimeConfig {
        date: Date::new(2026, 12, 3).unwrap(),
        utc_offset_minutes: 0,
    }
}

fn at(text: &str) -> Timestamp {
    TimeParser::new(time_config()).parse(text).unwrap()
}

fn crash(at: Timestamp, precision: Precision, thread: &str) -> CrashRecord {
    CrashRecord {
        at,
        precision,
        source: if precision == Precision::Minute {
            Source::FileList
        } else {
            Source::LogTail
        },
        thread: thread.to_owned(),
        signal: Some("SIGSEGV".to_owned()),
        loss: None,
        time_mismatch: false,
    }
}

fn records(crashes: Vec<CrashRecord>) -> Tombstones {
    let mut tombstones = Tombstones::empty();
    tombstones.records = crashes.len();
    tombstones.used = crashes.len();
    tombstones.crashes = crashes;
    tombstones
}

fn csv(rows: &[(Timestamp, u32)]) -> String {
    let mut csv = format!("{HEADER}\n");
    for (stamp, status) in rows {
        csv.push_str(&format!(
            "{}.{:06},{status},0,0,0,80\n",
            stamp.micros.div_euclid(1_000_000),
            stamp.micros.rem_euclid(1_000_000),
        ));
    }
    csv
}

fn shifted(stamp: Timestamp, delta_us: i64) -> Timestamp {
    Timestamp {
        micros: stamp.micros + delta_us,
        ..stamp
    }
}

fn joined(rows: &[(Timestamp, u32)]) -> Vec<JoinedRow> {
    let csv = csv(rows);
    let mut rows = Vec::new();
    let input = join_files(
        &[FileInfo { folder: 0 }],
        JoinConfig::default(),
        |_| {
            CsvReader::new(
                [csv.as_bytes()].into_iter(),
                Columns::default(),
                time_config(),
            )
        },
        |row| rows.push(row),
    )
    .unwrap();
    assert_eq!(input.input.unparsed, 0);
    assert_eq!(input.input.rows, rows.len() as u64);
    rows
}

fn analyze(rows: &[(Timestamp, u32)], tombstones: Tombstones) -> LossReport {
    let mut analyzer = LossAnalyzer::new(LossConfig::default())
        .unwrap()
        .with_tombstones(tombstones);
    for row in joined(rows) {
        analyzer.push(row).unwrap();
    }
    analyzer.finish()
}

fn unfinished(end: Timestamp, tombstones: Tombstones) -> LossReport {
    analyze(
        &[
            (shifted(end, -80_000), 200),
            (shifted(end, -40_000), 301),
            (end, 301),
        ],
        tombstones,
    )
}

#[test]
fn minute_windows_include_the_lower_limit_and_exclude_the_upper_limit() {
    let stamp = at("2026-12-03 01:52:00.000");
    for (end, expected, distance) in [
        ("2026-12-03 01:51:29.999", false, None),
        ("2026-12-03 01:51:30.000", true, Some(30.0)),
        ("2026-12-03 01:52:10.000", true, Some(0.0)),
        ("2026-12-03 01:53:29.999", true, Some(29.999)),
        ("2026-12-03 01:53:30.000", false, None),
    ] {
        let report = unfinished(
            at(end),
            records(vec![crash(stamp, Precision::Minute, "SLAM")]),
        );
        let loss = &report.losses[0];
        assert_eq!(loss.checks["crash"], Some(expected), "{end}");
        assert_eq!(loss.kind == Kind::Crash, expected, "{end}");
        assert_eq!(loss.crash.as_ref().map(|crash| crash.distance_s), distance);
        assert_eq!(report.crashes[0].loss, expected.then_some(loss.id));
        if expected {
            assert_eq!(report.chains[0].kind, Kind::Crash);
            assert_eq!(report.totals.by_kind.get("crash"), Some(&1));
        }
        assert_eq!(report.tombstones.used, 1);
    }
}

#[test]
fn millisecond_windows_include_both_limits_without_rounding_away_near_misses() {
    let stamp = at("2026-12-02 22:38:36.411");
    for (delta_us, expected) in [
        (-30_000_001, false),
        (-30_000_000, true),
        (30_000_000, true),
        (30_000_001, false),
        (30_001_000, false),
    ] {
        let report = unfinished(
            shifted(stamp, delta_us),
            records(vec![crash(stamp, Precision::Millisecond, "SLAM")]),
        );
        assert_eq!(report.losses[0].kind == Kind::Crash, expected, "{delta_us}");
    }
}

#[test]
fn crash_precedes_other_kinds_but_only_an_unfinished_loss_can_match() {
    let stamp = at("2026-12-03 01:52:00.000");
    let tombstones = || records(vec![crash(stamp, Precision::Minute, "SLAM")]);
    let rows = [
        (shifted(stamp, -2_000_000), 200),
        (stamp, 301),
        (shifted(stamp, 40_000), 301),
    ];
    let report = analyze(&rows, tombstones());
    assert_eq!(report.losses[0].checks["frame_gap"], Some(true));
    assert_eq!(report.losses[0].kind, Kind::Crash);
    let mut recovered = rows.to_vec();
    recovered.push((shifted(stamp, 80_000), 200));
    let report = analyze(&recovered, tombstones());
    assert_eq!(report.losses[0].checks["crash"], Some(false));
    assert_eq!(report.losses[0].kind, Kind::FrameGap);
    assert_eq!(report.crashes[0].loss, None);

    let report = analyze(&[(stamp, 200), (shifted(stamp, 40_000), 200)], tombstones());
    assert!(report.losses.is_empty());
    assert_eq!(report.crashes.len(), 1);
    assert_eq!(report.crashes[0].loss, None);
}

#[test]
fn missing_and_empty_tombstone_directories_have_different_checks() {
    let end = at("2026-12-03 01:52:00.000");
    let missing = unfinished(end, Tombstones::missing());
    assert_eq!(missing.losses[0].checks["crash"], None);
    assert_eq!(missing.losses[0].unchecked["crash"], "tombstones not found");
    assert!(!missing.tombstones.found);
    let empty = unfinished(end, Tombstones::empty());
    assert_eq!(empty.losses[0].checks["crash"], Some(false));
    assert!(!empty.losses[0].unchecked.contains_key("crash"));
    assert!(empty.tombstones.found);
}

#[test]
fn relative_loss_times_cannot_disprove_an_absolute_crash() {
    let csv = format!("{HEADER}\n0.000,200,0,0,0,80\n0.040,301,0,0,0,80\n0.080,301,0,0,0,80\n");
    for (tombstones, recovered, expected) in [
        (
            records(vec![crash(
                at("2026-12-03 01:52:00.000"),
                Precision::Minute,
                "SLAM",
            )]),
            false,
            None,
        ),
        (Tombstones::empty(), false, Some(false)),
        (
            records(vec![crash(
                at("2026-12-03 01:52:00.000"),
                Precision::Minute,
                "SLAM",
            )]),
            true,
            Some(false),
        ),
    ] {
        let csv = if recovered {
            format!("{csv}0.120,200,0,0,0,80\n")
        } else {
            csv.clone()
        };
        let mut analyzer = LossAnalyzer::new(LossConfig::default())
            .unwrap()
            .with_tombstones(tombstones);
        let mut reader = CsvReader::new(
            [csv.as_bytes()].into_iter(),
            Columns::default(),
            time_config(),
        );
        for row in reader.by_ref() {
            let row = row.unwrap();
            assert_eq!(row.time.base, openut_bundle::TimeBase::Relative);
            analyzer
                .push(JoinedRow {
                    session: 1,
                    file: 0,
                    row,
                })
                .unwrap();
        }
        let report = analyzer.finish();
        assert_eq!(report.losses[0].checks["crash"], expected);
        assert_ne!(report.losses[0].kind, Kind::Crash);
        assert!(report.losses[0].crash.is_none());
        if expected.is_none() {
            assert_eq!(
                report.losses[0].unchecked["crash"],
                "tombstone and loss clocks differ"
            );
        }
    }
}

#[test]
fn nearest_record_wins_then_earlier_time_and_unmatched_records_remain_sorted() {
    let end = at("2026-12-03 01:52:00.000");
    let earlier = crash(shifted(end, -10_000_000), Precision::Millisecond, "EARLY");
    let later = crash(shifted(end, 10_000_000), Precision::Millisecond, "LATE");
    let mut unmatched = crash(
        shifted(end, 90_000_000),
        Precision::Millisecond,
        "UNMATCHED",
    );
    unmatched.time_mismatch = true;
    let report = unfinished(
        end,
        records(vec![unmatched.clone(), later.clone(), earlier.clone()]),
    );
    assert_eq!(report.losses[0].crash.as_ref().unwrap().thread, "EARLY");
    assert_eq!(
        report
            .crashes
            .iter()
            .map(|r| r.thread.as_str())
            .collect::<Vec<_>>(),
        ["EARLY", "LATE", "UNMATCHED"]
    );
    assert_eq!(report.crashes[0].loss, Some(1));
    assert_eq!(report.crashes[1].loss, None);
    assert!(report.crashes[2].time_mismatch);
    let report = unfinished(
        end,
        records(vec![
            later,
            earlier,
            crash(shifted(end, 2_000_000), Precision::Millisecond, "NEAR"),
        ]),
    );
    assert_eq!(report.losses[0].crash.as_ref().unwrap().thread, "NEAR");
}

#[test]
fn a_later_unfinished_loss_preserves_the_existing_chain_inheritance() {
    let stamp = at("2026-12-03 01:52:00.000");
    let report = analyze(
        &[
            (shifted(stamp, -5_000_000), 200),
            (shifted(stamp, -3_000_000), 301),
            (shifted(stamp, -2_960_000), 200),
            (shifted(stamp, -2_920_000), 200),
            (shifted(stamp, -2_880_000), 301),
            (shifted(stamp, -2_840_000), 301),
        ],
        records(vec![crash(stamp, Precision::Minute, "SLAM")]),
    );
    assert_eq!(report.losses.len(), 2);
    assert_eq!(report.losses[0].kind, Kind::FrameGap);
    let later = &report.losses[1];
    assert!(later.unfinished && later.in_chain);
    assert_eq!(later.kind, Kind::FrameGap);
    assert_eq!(later.checks["crash"], None);
    assert_eq!(later.unchecked["crash"], "chain inherits its first loss");
    assert!(later.crash.is_none());
    assert_eq!(report.totals.by_kind.get("frame_gap"), Some(&2));
    assert_eq!(report.crashes[0].loss, None);
}

#[test]
fn one_record_reports_the_nearest_loss_when_sessions_overlap_its_minute() {
    let stamp = at("2026-12-03 01:52:00.000");
    for (offsets, expected) in [
        ([-10_000_000, 10_000_000], 2),
        ([10_000_000, 20_000_000], 1),
    ] {
        let mut analyzer = LossAnalyzer::new(LossConfig::default())
            .unwrap()
            .with_tombstones(records(vec![crash(stamp, Precision::Minute, "SLAM")]));
        // Separate sessions can lie within the same minute-wide crash interval.
        // A tie in distance is reported against the earlier loss ID.
        for (index, offset) in offsets.into_iter().enumerate() {
            let end = shifted(stamp, offset);
            for mut row in joined(&[(shifted(end, -40_000), 200), (end, 301)]) {
                row.session = index as u64 + 1;
                analyzer.push(row).unwrap();
            }
        }
        let report = analyzer.finish();
        assert_eq!(report.losses.len(), 2);
        assert!(report.losses.iter().all(|loss| loss.kind == Kind::Crash));
        assert_eq!(report.crashes[0].loss, Some(expected));
        assert_eq!(report.totals.by_kind.get("crash"), Some(&2));
    }
}
