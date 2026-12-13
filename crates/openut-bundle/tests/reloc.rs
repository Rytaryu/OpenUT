use openut_bundle::reloc::{RelocAnalyzer, RelocStartup, RelocWindow};
use openut_bundle::{Date, MAX_LINE_BYTES, TimeConfig, TimeParser};

fn config() -> TimeConfig {
    TimeConfig {
        date: Date::new(2026, 12, 13).unwrap(),
        utc_offset_minutes: 0,
    }
}

fn at(seconds: &str) -> i64 {
    TimeParser::new(config())
        .parse(&format!("12-12 16:35:{seconds}"))
        .unwrap()
        .micros
}

fn window(id: u64, start: &str, end: &str) -> RelocWindow {
    RelocWindow {
        id,
        session: 0,
        start: at(start),
        end: at(end),
        unfinished: false,
        selected: true,
    }
}

fn line(seconds: &str, fields: &str) -> Vec<u8> {
    format!("12-12 16:35:{seconds}   1 2 I SLAM : [RelocByFeature] {fields}\n").into_bytes()
}

fn candidate(seconds: &str, inliers: u64) -> Vec<u8> {
    line(
        seconds,
        &format!("type: 0, KF ID: 0-9876, inliers: {inliers}"),
    )
}

#[test]
fn documented_fields_have_exact_counts_medians_types_and_no_raw_identifiers() {
    let mut analyzer = RelocAnalyzer::new(
        config(),
        0,
        1_000_000,
        vec![window(1, "43.000", "50.000")],
        vec![],
    );
    for (index, value) in [52, 58, 60, 53, 59].into_iter().enumerate() {
        let fields = format!(
            "inliers: {value}, KF ID: {}, type: {}, Reloc_CamID: 99",
            if index == 0 { "0-9876" } else { "KF-other" },
            u64::from(index == 4)
        );
        analyzer.push(&line(&format!("4{}.000", index + 3), &fields));
    }
    for bytes in [
        line("47.000", "type: 0, KF ID: a"),
        line("47.000", "type: 0.5, KF ID: a, inliers: 50"),
        line("99.000", "type: 0, KF ID: a, inliers: 50"),
        line("47.000", "type: -1, KF ID: a, inliers: 50"),
    ] {
        analyzer.push(&bytes);
    }
    analyzer.push(b"not a time or a candidate\n");
    let (stats, results) = analyzer.finish();
    assert_eq!(
        (stats.lines, stats.unparsed, stats.assigned, stats.outside),
        (9, 4, 5, 0)
    );
    let summary = &results[&1];
    assert_eq!(
        (
            summary.lines,
            summary.inlier_max,
            summary.inlier_median,
            summary.keyframes
        ),
        (5, Some(60), Some(58.0), 2)
    );
    assert_eq!(
        summary
            .by_type
            .iter()
            .map(|item| (item.kind, item.lines))
            .collect::<Vec<_>>(),
        vec![(0, 4), (1, 1)]
    );
    assert!(!format!("{summary:?}").contains("9876"));
    let mut analyzer =
        RelocAnalyzer::new(config(), 0, 0, vec![window(1, "43.000", "50.000")], vec![]);
    for value in [52, 58, 60, 53] {
        analyzer.push(&candidate("44.000", value));
    }
    assert_eq!(analyzer.finish().1[&1].inlier_median, Some(55.5));
}

#[test]
fn exact_boundaries_unique_overlap_and_unfinished_end_are_inclusive_only_as_specified() {
    let mut last = window(4, "20.000", "21.000");
    last.unfinished = true;
    let mut analyzer = RelocAnalyzer::new(
        config(),
        0,
        1_000_000,
        vec![
            window(1, "10.000", "10.200"),
            window(2, "10.400", "10.600"),
            window(3, "10.800", "11.000"),
            last,
        ],
        vec![],
    );
    for seconds in [
        "09.900", "10.100", "10.300", "10.500", "10.700", "21.000", "21.001",
    ] {
        analyzer.push(&candidate(seconds, 50));
    }
    let (stats, results) = analyzer.finish();
    assert_eq!((stats.assigned, stats.outside), (6, 1));
    assert_eq!(
        results.values().map(|r| r.lines).collect::<Vec<_>>(),
        vec![2, 2, 1, 1]
    );
    let mut analyzer = RelocAnalyzer::new(
        config(),
        0,
        1_000_000,
        vec![window(1, "10.000", "11.000")],
        vec![],
    );
    for seconds in ["08.999", "09.000", "11.000"] {
        analyzer.push(&candidate(seconds, 50));
    }
    let (stats, results) = analyzer.finish();
    assert_eq!(
        (stats.assigned, stats.outside, results[&1].lines),
        (1, 2, 1)
    );
}

#[test]
fn excluded_losses_startup_and_session_ties_are_resolved_before_output_filtering() {
    let mut excluded = window(1, "09.600", "09.900");
    excluded.selected = false;
    let mut analyzer = RelocAnalyzer::new(
        config(),
        0,
        1_000_000,
        vec![excluded, window(2, "10.200", "10.500")],
        vec![],
    );
    for seconds in ["09.400", "09.700", "09.950"] {
        analyzer.push(&candidate(seconds, 50));
    }
    let (stats, results) = analyzer.finish();
    assert_eq!((stats.assigned, stats.outside), (1, 2));
    assert_eq!(results[&2].lines, 1);
    assert!(!results.contains_key(&1));
    let mut analyzer = RelocAnalyzer::new(
        config(),
        0,
        1_000_000,
        vec![window(1, "10.000", "11.000")],
        vec![RelocStartup {
            start: at("08.000"),
            end: at("09.500"),
            unfinished: false,
        }],
    );
    for seconds in ["09.200", "09.700", "10.200"] {
        analyzer.push(&candidate(seconds, 50));
    }
    let (stats, _) = analyzer.finish();
    assert_eq!((stats.assigned, stats.outside), (2, 1));
    let mut later = window(2, "10.000", "11.000");
    later.session = 2;
    let mut earlier = window(1, "10.000", "11.000");
    earlier.session = 1;
    let mut analyzer = RelocAnalyzer::new(config(), 0, 1_000_000, vec![later, earlier], vec![]);
    analyzer.push(&candidate("10.100", 50));
    let (_, results) = analyzer.finish();
    assert_eq!((results[&1].lines, results[&2].lines), (1, 0));
}

#[test]
fn arbitrary_chunks_files_and_line_order_preserve_results_and_bounded_line_failures() {
    let bytes = [
        candidate("10.100", 52),
        candidate("10.200", 58),
        candidate("10.300", 60),
    ]
    .concat();
    let run = |chunks: Vec<&[u8]>| {
        let mut a = RelocAnalyzer::new(config(), 0, 0, vec![window(1, "10.000", "11.000")], vec![]);
        for chunk in chunks {
            a.push(chunk);
        }
        a.finish()
    };
    let whole = run(vec![&bytes]);
    let pieces = run(bytes.chunks(1).collect());
    assert_eq!(whole, pieces);
    let reversed = [
        candidate("10.300", 60),
        candidate("10.200", 58),
        candidate("10.100", 52),
    ]
    .concat();
    assert_eq!(whole, run(vec![&reversed]));
    let mut a = RelocAnalyzer::new(config(), 0, 0, vec![window(1, "10.000", "11.000")], vec![]);
    a.push(b"12-12 16:35:10.100 [RelocByFeature] type: 0, KF ID: a");
    a.finish_file();
    a.push(b", inliers: 50\n");
    let mut oversized = vec![b'x'; MAX_LINE_BYTES + 1];
    oversized.extend(b"[RelocByFeature]\n");
    a.push(&oversized);
    a.push(b"12-12 16:35:10.200 [RelocByFeature] type: 0, KF ID: a, inliers: 60");
    let (stats, results) = a.finish();
    assert_eq!((stats.lines, stats.unparsed, stats.assigned), (3, 2, 1));
    assert_eq!(results[&1].inlier_max, Some(60));
    // A numeric epoch is valid to the general time parser, but not sys_log.
    // Reject it before it can select a different format for later valid lines.
    let mut a = RelocAnalyzer::new(config(), 0, 0, vec![window(1, "10.000", "11.000")], vec![]);
    a.push(b"179709331020000000 [RelocByFeature] type: 0, KF ID: a, inliers: 50\n");
    a.push(&candidate("10.200", 60));
    let (stats, results) = a.finish();
    assert_eq!((stats.lines, stats.unparsed, stats.assigned), (2, 1, 1));
    assert_eq!(results[&1].inlier_max, Some(60));
}

#[test]
fn clock_correction_year_rollover_and_unmatched_preclock_rows_are_not_special_cased() {
    let time = TimeConfig {
        date: Date::new(2027, 1, 2).unwrap(),
        utc_offset_minutes: 9 * 60,
    };
    let parse = |value: &str| TimeParser::new(time).parse(value).unwrap().micros;
    let start = parse("12-31 23:59:59.900");
    let mut a = RelocAnalyzer::new(
        time,
        100_000,
        0,
        vec![RelocWindow {
            id: 1,
            session: 0,
            start: start + 100_000,
            end: start + 300_000,
            unfinished: false,
            selected: true,
        }],
        vec![],
    );
    a.push(b"12-31 23:59:59.900 1 2 I SLAM : [RelocByFeature] type: 1, KF ID: a, inliers: 50\n09-15 13:58:56.843 1 2 I SLAM : [RelocByFeature] type: 1, KF ID: b, inliers: 60\n");
    let (stats, results) = a.finish();
    assert_eq!((stats.assigned, stats.outside), (1, 1));
    assert_eq!(results[&1].inlier_max, Some(50));
    let september = parse("09-15 13:58:56.843");
    let mut a = RelocAnalyzer::new(
        time,
        0,
        0,
        vec![RelocWindow {
            id: 1,
            session: 0,
            start: september,
            end: september + 1_000_000,
            unfinished: false,
            selected: true,
        }],
        vec![],
    );
    a.push(b"09-15 13:58:56.843 [RelocByFeature] type: 1, KF ID: a, inliers: 60\n");
    let (stats, _) = a.finish();
    assert_eq!(stats.assigned, 1); // No month-based pre-clock suppression.
}
