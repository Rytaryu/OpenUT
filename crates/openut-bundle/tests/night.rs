use std::collections::BTreeMap;

use openut_bundle::loss::{Chain, Kind, Loss, LossReport, LossValues, Reason, Totals};
use openut_bundle::night::{
    Basis, DaySummary, DayTracker, Exclusion, HubMapInterval, MapCheck, MapState, NightConfig,
    NightDevice, NightRow, TimeInterval, day_rows, night_rows,
};
use openut_bundle::{
    Date, MapCounts, MapRole, MapSession, SavedMap, TimeBase, TimeConfig, TimeParser, Timestamp,
};

const OLD_HUB: &str = "2026-11-25 22:00:05.000";
const OLD_TRACKER: &str = "2026-11-25 21:55:05.000";
const FIRST_DAY: &str = "2026-11-28 00:00:00.000";
const LAST_DAY: &str = "2026-11-30 00:00:00.000";

fn date(day: u8) -> Date {
    Date::new(2026, 11, day).unwrap()
}

fn at(text: &str) -> i64 {
    let time = TimeParser::new(TimeConfig {
        date: date(28),
        utc_offset_minutes: 0,
    })
    .parse(text)
    .unwrap();
    assert_eq!(time.base, TimeBase::Absolute);
    time.micros
}

fn timestamp(text: &str) -> Timestamp {
    Timestamp {
        micros: at(text),
        base: TimeBase::Absolute,
    }
}
fn seconds(from: i64, to: i64) -> f64 {
    (to - from) as f64 / 1_000_000.0
}
fn close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-8, "{actual} != {expected}");
}

fn map_interval(from: &str, to: &str, state: MapState, created: Option<&str>) -> HubMapInterval {
    HubMapInterval {
        from: at(from),
        to: at(to),
        state,
        created_at: created.map(at),
    }
}

fn summaries(intervals: &[HubMapInterval]) -> Vec<DaySummary> {
    [
        (date(28), FIRST_DAY, "2026-11-29 00:00:00.000"),
        (date(29), "2026-11-29 00:00:00.000", LAST_DAY),
    ]
    .into_iter()
    .map(|(date, from, to)| {
        let from = at(from);
        let to = at(to);
        DaySummary {
            date,
            observed_until: to,
            map_age_days: Some(3),
            trackers: Vec::new(),
            map_intervals: intervals
                .iter()
                .filter_map(|interval| {
                    let left = interval.from.max(from);
                    let right = interval.to.min(to);
                    (left < right).then_some(HubMapInterval {
                        from: left,
                        to: right,
                        ..*interval
                    })
                })
                .collect(),
        }
    })
    .collect()
}

fn steady_summaries() -> Vec<DaySummary> {
    summaries(&[map_interval(
        FIRST_DAY,
        LAST_DAY,
        MapState::Ready,
        Some(OLD_HUB),
    )])
}

fn map_record(created: Option<&str>, loaded_at: Option<&str>, saved: bool) -> MapSession {
    MapSession {
        device_index: 7,
        session: 0,
        role: Some(MapRole::Client),
        map: Some("MAP-A".to_owned()),
        map_created: created.map(str::to_owned),
        loaded: loaded_at.map(|value| MapCounts {
            kf: 110,
            mp: 865,
            at: Some(value.to_owned()),
        }),
        saved: saved.then_some(SavedMap {
            kf: 112,
            mp: 854,
            at: None,
            order: 2,
        }),
        fov_first: Some(65.0),
        fov_last: Some(72.0),
        matched_first: None,
        matched_last: None,
    }
}

fn loss(id: u64, from: &str, to: &str, kind: Kind, chain: u64) -> Loss {
    let start = timestamp(from);
    let end = timestamp(to);
    let duration_s = seconds(start.micros, end.micros);
    Loss {
        id,
        session: 1,
        start,
        end,
        duration_s,
        frames: (duration_s * 25.0) as u64,
        unfinished: false,
        kind,
        chain,
        in_chain: id != chain,
        checks: BTreeMap::new(),
        unchecked: BTreeMap::new(),
        reason: Reason::default(),
        drift_m: None,
        drift: None,
        drift_max_at: None,
        drift_end_m: None,
        weak_recovery: None,
        post_inlier: None,
        jump_m: None,
        values: LossValues::default(),
        runaway: None,
        runaway_nearest: None,
        crash: None,
    }
}

fn device(from: &str, to: &str, mut losses: Vec<Loss>, maps: Vec<MapSession>) -> NightDevice {
    let from = at(from);
    let to = at(to);
    losses.sort_by_key(|loss| loss.start);
    let mut tracking = Vec::new();
    let mut cursor = from;
    let mut chains: BTreeMap<u64, Chain> = BTreeMap::new();
    let mut totals = Totals::default();
    for loss in &losses {
        assert!(cursor <= loss.start.micros && loss.end.micros <= to);
        if cursor < loss.start.micros {
            tracking.push(TimeInterval {
                from: cursor,
                to: loss.start.micros,
            });
        }
        cursor = loss.end.micros;
        totals.lost_s += loss.duration_s;
        totals.losses += 1;
        *totals.by_kind.entry(loss.kind.as_str()).or_default() += 1;
        let chain = chains.entry(loss.chain).or_insert(Chain {
            id: loss.chain,
            session: loss.session,
            start: loss.start,
            end: loss.end,
            losses: 0,
            lost_s: 0.0,
            kind: loss.kind,
        });
        chain.end = loss.end;
        chain.losses += 1;
        chain.lost_s += loss.duration_s;
    }
    if cursor < to {
        tracking.push(TimeInterval { from: cursor, to });
    }
    totals.tracking_s = tracking
        .iter()
        .map(|span| seconds(span.from, span.to))
        .sum();
    NightDevice {
        device_index: 7,
        report: LossReport {
            losses,
            chains: chains.into_values().collect(),
            totals,
            ..LossReport::default()
        },
        tracking,
        maps,
    }
}

fn rows(summary: &[DaySummary], device: NightDevice) -> Vec<NightRow> {
    night_rows(NightConfig::new(date(28)), summary, &[device]).unwrap()
}

fn count_kind(row: &NightRow, kind: Kind) -> u64 {
    row.by_kind
        .as_ref()
        .unwrap()
        .get(kind.as_str())
        .copied()
        .unwrap_or(0)
}

#[test]
fn a_steady_map_populates_the_night_row_and_merges_midnight_summary_boundaries() {
    let from = "2026-11-28 22:00:00.000";
    let device = device(
        from,
        "2026-11-29 02:00:00.000",
        vec![loss(
            1,
            "2026-11-28 23:00:00.000",
            "2026-11-28 23:00:30.000",
            Kind::VisualFeatures,
            1,
        )],
        vec![map_record(Some(OLD_TRACKER), Some(from), true)],
    );
    let output = rows(&steady_summaries(), device);
    assert_eq!(
        output.len(),
        1,
        "a calendar midnight is not a map change: {output:#?}"
    );
    let row = &output[0];
    assert_eq!(row.basis, Basis::Night);
    assert_eq!(row.date, date(28));
    assert_eq!(row.from, at("2026-11-28 12:00:00.000"));
    assert_eq!(row.to, at("2026-11-29 12:00:00.000"));
    assert_eq!(row.device_index, Some(7));
    assert!(row.slots.is_empty());
    assert_eq!(row.role, Some(MapRole::Client));
    assert_eq!(row.map_state, MapState::Ready);
    assert_eq!(row.map_created_hub, Some(at(OLD_HUB)));
    assert_eq!(row.map_age_days, Some(3));
    assert_eq!(row.map_check, MapCheck::Matched);
    assert_eq!(row.map_created_tracker, Some(at(OLD_TRACKER)));
    assert!(row.comparable);
    assert_eq!(row.excluded, None);
    assert_eq!((row.kf_loaded, row.mp_loaded), (Some(110), Some(865)));
    assert_eq!((row.kf_saved, row.mp_saved), (Some(112), Some(854)));
    assert_eq!((row.fov_first, row.fov_last), (Some(65.0), Some(72.0)));
    close(row.tracking_s, 14_370.0);
    close(row.lost_s, 30.0);
    close(row.lost_per_hour_s.unwrap(), 30.0 / 14_370.0 * 3600.0);
    assert_eq!(row.losses, 1);
    assert_eq!(count_kind(row, Kind::VisualFeatures), 1);
    close(row.longest_chain_s.unwrap(), 30.0);
}

#[test]
fn noon_splits_loss_and_chain_time_but_counts_the_start_only_once() {
    let from = "2026-11-29 11:59:00.000";
    let device = device(
        from,
        "2026-11-29 12:01:00.000",
        vec![loss(
            1,
            "2026-11-29 11:59:50.000",
            "2026-11-29 12:00:20.000",
            Kind::VisualFeatures,
            1,
        )],
        vec![map_record(Some(OLD_TRACKER), Some(from), false)],
    );
    let mut summaries = steady_summaries();
    summaries.push(DaySummary {
        date: date(30),
        observed_until: at("2026-12-01 00:00:00.000"),
        map_age_days: Some(5),
        trackers: Vec::new(),
        map_intervals: vec![map_interval(
            LAST_DAY,
            "2026-12-01 00:00:00.000",
            MapState::Ready,
            Some(OLD_HUB),
        )],
    });
    let before = night_rows(
        NightConfig::new(date(28)),
        &summaries,
        std::slice::from_ref(&device),
    )
    .unwrap();
    let after = night_rows(NightConfig::new(date(29)), &summaries, &[device]).unwrap();
    assert_eq!(before.len(), 1);
    assert_eq!(after.len(), 1);
    for (row, lost, tracking, starts) in [(&before[0], 10.0, 50.0, 1), (&after[0], 20.0, 40.0, 0)] {
        close(row.lost_s, lost);
        close(row.tracking_s, tracking);
        close(row.longest_chain_s.unwrap(), lost);
        assert_eq!(row.losses, starts);
        assert_eq!(count_kind(row, Kind::VisualFeatures), starts);
        close(row.lost_per_hour_s.unwrap(), lost / tracking * 3600.0);
    }
}

#[test]
fn a_missing_daily_summary_creates_an_excluded_interval_without_an_old_map_date() {
    let from = "2026-11-28 22:00:00.000";
    let device = device(
        from,
        "2026-11-29 02:00:00.000",
        Vec::new(),
        vec![map_record(Some(OLD_TRACKER), Some(from), false)],
    );
    let output = rows(&steady_summaries()[..1], device);
    assert_eq!(output.len(), 2);
    let missing = output
        .iter()
        .find(|row| row.excluded == Some(Exclusion::NoSummary))
        .unwrap();
    assert_eq!(missing.from, at("2026-11-29 00:00:00.000"));
    assert_eq!(missing.to, at("2026-11-29 12:00:00.000"));
    assert_eq!(missing.map_created_hub, None);
    assert_eq!(missing.map_age_days, None);
    assert!(!missing.comparable);
    close(missing.tracking_s, 7200.0);
}

#[test]
fn no_tracking_time_produces_no_rate() {
    let from = "2026-11-28 23:00:00.000";
    let to = "2026-11-28 23:00:30.000";
    let device = device(
        from,
        to,
        vec![loss(1, from, to, Kind::FrameGap, 1)],
        vec![map_record(Some(OLD_TRACKER), Some(from), false)],
    );
    let output = rows(&steady_summaries(), device);
    assert_eq!(output.len(), 1);
    close(output[0].tracking_s, 0.0);
    close(output[0].lost_s, 30.0);
    assert_eq!(output[0].lost_per_hour_s, None);
}

fn setup_summaries(start: &str, end: &str) -> Vec<DaySummary> {
    summaries(&[
        map_interval(FIRST_DAY, start, MapState::Ready, Some(OLD_HUB)),
        map_interval(start, end, MapState::Building, None),
        map_interval(end, LAST_DAY, MapState::Ready, Some(end)),
    ])
}

fn setup_maps(from: &str, saved_created: Option<&str>) -> Vec<MapSession> {
    let old = map_record(Some(OLD_TRACKER), Some(from), false);
    let mut new = map_record(saved_created, None, true);
    new.map = Some("MAP-B".to_owned());
    // Read time places the old map before setup. The saved-only map remains
    // unplaced and can verify the new interval by its creation time.
    vec![old, new]
}

#[test]
fn setup_matches_a_placed_load_and_an_unplaced_save_to_their_maps() {
    let start = "2026-11-29 00:00:30.000";
    let end = "2026-11-29 00:05:00.000";
    let from = "2026-11-28 22:00:00.000";
    let losses = vec![
        loss(
            1,
            "2026-11-28 23:00:00.000",
            "2026-11-28 23:00:30.000",
            Kind::VisualFeatures,
            1,
        ),
        loss(
            2,
            "2026-11-29 01:00:00.000",
            "2026-11-29 01:00:10.000",
            Kind::FrameGap,
            2,
        ),
    ];
    for saved_created in [Some(start), None] {
        let device = device(
            from,
            "2026-11-29 02:00:00.000",
            losses.clone(),
            setup_maps(from, saved_created),
        );
        let output = rows(&setup_summaries(start, end), device);
        assert_eq!(output.len(), 3);
        let old = &output[0];
        let building = &output[1];
        let new = &output[2];
        assert_eq!(old.map_age_days, Some(3));
        assert_eq!(new.map_age_days, Some(0));
        assert_eq!(old.map_check, MapCheck::Matched);
        assert!(old.comparable);
        assert_eq!(old.map_created_tracker, Some(at(OLD_TRACKER)));
        assert_eq!(old.losses, 1);
        assert_eq!(new.losses, 1);
        assert_eq!(building.excluded, Some(Exclusion::Building));
        assert!(!building.comparable);
        assert_eq!(building.map_created_hub, None);
        assert_eq!(building.map_age_days, None);
        close(seconds(building.from, building.to), 270.0);
        if saved_created.is_some() {
            assert_eq!(new.map_check, MapCheck::Matched);
            assert!(new.comparable);
            assert_eq!(new.map_created_tracker, Some(at(start)));
            assert_eq!(new.excluded, None);
        } else {
            assert_eq!(new.map_check, MapCheck::HubOnly);
            assert!(!new.comparable);
            assert_eq!(new.excluded, Some(Exclusion::Unverified));
        }
    }
}

#[test]
fn cancelling_setup_never_reuses_the_previous_map_date() {
    let start = "2026-11-28 23:35:08.000";
    let cancel = "2026-11-28 23:35:17.000";
    let summary = summaries(&[
        map_interval(FIRST_DAY, start, MapState::Ready, Some(OLD_HUB)),
        map_interval(start, cancel, MapState::Building, None),
        map_interval(cancel, LAST_DAY, MapState::None, None),
    ]);
    let from = "2026-11-28 22:00:00.000";
    let device = device(
        from,
        "2026-11-29 02:00:00.000",
        Vec::new(),
        vec![map_record(Some(OLD_TRACKER), Some(from), false)],
    );
    let output = rows(&summary, device);
    assert_eq!(output.len(), 3);
    assert_eq!(output[1].excluded, Some(Exclusion::Building));
    assert_eq!(output[2].excluded, Some(Exclusion::NoMap));
    for row in &output[1..] {
        assert!(!row.comparable);
        assert_eq!(row.map_created_hub, None);
        assert_eq!(row.map_age_days, None);
    }
    assert_eq!(output[2].to, at("2026-11-29 12:00:00.000"));
}

#[test]
fn tracker_map_time_must_be_within_the_inclusive_nine_hundred_second_range() {
    let from = "2026-11-28 22:00:00.000";
    for (created, matched) in [
        ("2026-11-25 21:45:05.000", true),
        ("2026-11-25 21:45:04.999", false),
        (OLD_HUB, true),
        ("2026-11-25 22:00:05.001", false),
    ] {
        let device = device(
            from,
            "2026-11-29 02:00:00.000",
            Vec::new(),
            vec![map_record(Some(created), Some(from), false)],
        );
        let output = rows(&steady_summaries(), device);
        assert_eq!(output.len(), 1);
        assert_eq!(
            output[0].map_check,
            if matched {
                MapCheck::Matched
            } else {
                MapCheck::Mismatch
            }
        );
        assert_eq!(output[0].comparable, matched);
        assert_eq!(
            output[0].excluded,
            if matched {
                None
            } else {
                Some(Exclusion::MapMismatch)
            }
        );
    }
}

#[test]
fn a_stable_night_without_slam_details_is_comparable_but_unknown_map_dates_are_not() {
    let device = device(
        "2026-11-28 22:00:00.000",
        "2026-11-29 02:00:00.000",
        Vec::new(),
        Vec::new(),
    );
    let output = rows(&steady_summaries(), device.clone());
    assert_eq!(output.len(), 1);
    assert_eq!(output[0].map_check, MapCheck::HubOnly);
    assert!(output[0].comparable);
    assert_eq!(output[0].excluded, None);
    for (state, exclusion) in [
        (MapState::Unknown, Exclusion::UnknownMap),
        (MapState::Ready, Exclusion::UnknownMap),
    ] {
        let output = rows(
            &summaries(&[map_interval(FIRST_DAY, LAST_DAY, state, None)]),
            device.clone(),
        );
        assert_eq!(output.len(), 1);
        assert_eq!(output[0].excluded, Some(exclusion));
        assert!(!output[0].comparable);
        assert_eq!(output[0].map_created_hub, None);
        assert_eq!(output[0].map_age_days, None);
    }
}

#[test]
fn day_mode_keeps_daily_slots_and_age_and_marks_multiple_map_intervals_changed() {
    let from = at(FIRST_DAY);
    let observed = at("2026-11-28 23:00:00.000");
    let created = at("2026-11-25 08:00:05.000");
    let mut summary = DaySummary {
        date: date(28),
        observed_until: observed,
        map_age_days: Some(3),
        map_intervals: vec![HubMapInterval {
            from,
            to: observed,
            state: MapState::Ready,
            created_at: Some(created),
        }],
        trackers: vec![
            DayTracker {
                slots: vec![2, 8],
                tracking_s: 3600.0,
                lost_s: 30.0,
                losses: 2,
            },
            DayTracker {
                slots: vec![5],
                tracking_s: 0.0,
                lost_s: 5.0,
                losses: 1,
            },
        ],
    };
    let output = day_rows(date(28), 0, &summary).unwrap();
    assert_eq!(output.len(), 2);
    for row in &output {
        assert_eq!(row.basis, Basis::Day);
        assert_eq!(row.date, date(28));
        assert_eq!(row.from, from);
        assert_eq!(row.to, observed);
        assert_eq!(row.device_index, None);
        assert_eq!(row.map_check, MapCheck::HubOnly);
        assert_eq!(row.map_created_hub, Some(created));
        assert_eq!(row.map_age_days, Some(3));
        assert!(row.comparable);
        assert_eq!(row.excluded, None);
        assert_eq!(row.by_kind, None);
        assert_eq!(row.longest_chain_s, None);
    }
    assert_eq!(output[0].slots, [2, 8]);
    close(output[0].lost_per_hour_s.unwrap(), 30.0);
    assert_eq!(output[1].slots, [5]);
    assert_eq!(output[1].lost_per_hour_s, None);
    summary.map_intervals = vec![
        HubMapInterval {
            from,
            to: at("2026-11-28 12:00:00.000"),
            state: MapState::Ready,
            created_at: Some(created),
        },
        HubMapInterval {
            from: at("2026-11-28 12:00:00.000"),
            to: observed,
            state: MapState::Building,
            created_at: None,
        },
    ];
    let output = day_rows(date(28), 0, &summary).unwrap();
    assert!(
        output
            .iter()
            .all(|row| !row.comparable && row.excluded == Some(Exclusion::MapChanged))
    );
}

#[test]
fn one_loss_across_a_map_change_is_clipped_to_ten_three_hundred_and_ten_seconds() {
    let start = "2026-11-29 00:00:00.000";
    let end = "2026-11-29 00:05:00.000";
    let from = "2026-11-28 23:59:00.000";
    let device = device(
        from,
        "2026-11-29 00:06:00.000",
        vec![loss(
            1,
            "2026-11-28 23:59:50.000",
            "2026-11-29 00:05:10.000",
            Kind::VisualFeatures,
            1,
        )],
        setup_maps(from, Some(start)),
    );
    let output = rows(&setup_summaries(start, end), device);
    assert_eq!(output.len(), 3);
    for (index, (lost, tracking, starts)) in [(10.0, 50.0, 1), (300.0, 0.0, 0), (10.0, 50.0, 0)]
        .into_iter()
        .enumerate()
    {
        let row = &output[index];
        close(row.lost_s, lost);
        close(row.tracking_s, tracking);
        close(row.longest_chain_s.unwrap(), lost);
        assert_eq!(row.losses, starts);
        assert_eq!(count_kind(row, Kind::VisualFeatures), starts);
        if tracking > 0.0 {
            close(row.lost_per_hour_s.unwrap(), 720.0);
        } else {
            assert_eq!(row.lost_per_hour_s, None);
        }
    }
    assert_eq!(output[1].excluded, Some(Exclusion::Building));
    close(output.iter().map(|row| row.lost_s).sum(), 320.0);
}

#[test]
fn longest_chain_sums_only_lost_time_and_excludes_recovery_gaps() {
    let from = "2026-11-28 22:00:00.000";
    let losses = vec![
        loss(
            1,
            "2026-11-28 23:00:00.000",
            "2026-11-28 23:01:00.000",
            Kind::VisualFeatures,
            1,
        ),
        loss(
            2,
            "2026-11-28 23:01:20.000",
            "2026-11-28 23:03:20.000",
            Kind::VisualFeatures,
            1,
        ),
        loss(
            3,
            "2026-11-29 01:00:00.000",
            "2026-11-29 01:00:50.000",
            Kind::Unknown,
            3,
        ),
    ];
    let device = device(
        from,
        "2026-11-29 02:00:00.000",
        losses,
        vec![map_record(Some(OLD_TRACKER), Some(from), false)],
    );
    let output = rows(&steady_summaries(), device);
    assert_eq!(output.len(), 1);
    close(output[0].lost_s, 230.0);
    close(output[0].tracking_s, 14_170.0);
    close(output[0].longest_chain_s.unwrap(), 180.0);
    assert_eq!(output[0].losses, 3);
    assert_eq!(count_kind(&output[0], Kind::VisualFeatures), 2);
    assert_eq!(count_kind(&output[0], Kind::Unknown), 1);
}

#[test]
fn the_clock_offset_moves_loss_boundaries_and_map_times_exactly_once() {
    let from = "2026-11-29 11:59:00.000";
    // The tracker map is 920 seconds early before correction; +20 seconds
    // places it on the inclusive 900-second matching boundary.
    let raw_created = "2026-11-25 21:44:45.000";
    let device = device(
        from,
        "2026-11-29 12:01:00.000",
        vec![loss(
            1,
            "2026-11-29 11:59:50.000",
            "2026-11-29 12:00:05.000",
            Kind::VisualFeatures,
            1,
        )],
        vec![map_record(
            Some(raw_created),
            Some("2026-11-29 12:00:00.000"),
            false,
        )],
    );
    let mut summaries = steady_summaries();
    summaries.push(DaySummary {
        date: date(30),
        observed_until: at("2026-12-01 00:00:00.000"),
        map_age_days: Some(5),
        trackers: Vec::new(),
        map_intervals: vec![map_interval(
            LAST_DAY,
            "2026-12-01 00:00:00.000",
            MapState::Ready,
            Some(OLD_HUB),
        )],
    });
    let before = night_rows(
        NightConfig {
            clock_offset_s: 20.0,
            ..NightConfig::new(date(28))
        },
        &summaries,
        std::slice::from_ref(&device),
    )
    .unwrap();
    let after = night_rows(
        NightConfig {
            clock_offset_s: 20.0,
            ..NightConfig::new(date(29))
        },
        &summaries,
        &[device],
    )
    .unwrap();
    assert_eq!(before.len(), 1);
    assert_eq!(after.len(), 1);
    close(before[0].lost_s, 0.0);
    assert_eq!(before[0].losses, 0);
    close(before[0].tracking_s, 40.0);
    close(after[0].lost_s, 15.0);
    assert_eq!(after[0].losses, 1);
    close(after[0].tracking_s, 65.0);
    assert_eq!(after[0].map_check, MapCheck::Matched);
    assert_eq!(
        after[0].map_created_tracker,
        Some(at(raw_created) + 20_000_000)
    );
    assert_eq!(after[0].map_created_hub, Some(at(OLD_HUB)));
}

#[test]
fn time_after_a_present_but_incomplete_summary_is_still_no_summary() {
    let mut summaries = steady_summaries();
    let observed = at("2026-11-29 02:00:00.000");
    summaries[1].observed_until = observed;
    summaries[1].map_intervals[0].to = observed;
    let from = "2026-11-28 22:00:00.000";
    let device = device(
        from,
        "2026-11-29 04:00:00.000",
        Vec::new(),
        vec![map_record(Some(OLD_TRACKER), Some(from), false)],
    );
    let output = rows(&summaries, device);
    assert_eq!(output.len(), 2);
    let unknown = &output[1];
    assert_eq!(unknown.from, observed);
    assert_eq!(unknown.to, at("2026-11-29 12:00:00.000"));
    assert_eq!(unknown.excluded, Some(Exclusion::NoSummary));
    assert!(!unknown.comparable);
    assert_eq!(unknown.map_created_hub, None);
    assert_eq!(unknown.map_age_days, None);
    close(unknown.tracking_s, 7200.0);
}

#[test]
fn timeless_matching_records_verify_the_map_without_inventing_metric_order() {
    // #359 permits matching several possible creation times. The newest
    // matching time verifies identity; missing read times cannot order metrics.
    let from = "2026-11-28 22:00:00.000";
    for same_time in [false, true] {
        let mut first = map_record(Some(OLD_TRACKER), None, false);
        first.loaded = Some(MapCounts {
            kf: 110,
            mp: 865,
            at: None,
        });
        let mut second = map_record(
            Some(if same_time { OLD_TRACKER } else { OLD_HUB }),
            None,
            false,
        );
        second.session = 1;
        second.loaded = Some(MapCounts {
            kf: 220,
            mp: 1730,
            at: None,
        });
        second.fov_first = Some(75.0);
        second.fov_last = Some(85.0);
        let device = device(
            from,
            "2026-11-29 02:00:00.000",
            Vec::new(),
            vec![first, second],
        );
        let output = rows(&steady_summaries(), device);
        assert_eq!(output.len(), 1);
        assert_eq!(output[0].map_check, MapCheck::Matched);
        assert_eq!(
            output[0].map_created_tracker,
            Some(at(if same_time { OLD_TRACKER } else { OLD_HUB }))
        );
        assert_eq!(output[0].kf_loaded, None);
        assert_eq!(output[0].mp_loaded, None);
        assert_eq!(output[0].fov_first, None);
        assert_eq!(output[0].fov_last, None);
    }
}

fn setup_output(maps: Vec<MapSession>) -> Vec<NightRow> {
    let start = "2026-11-29 00:00:30.000";
    let end = "2026-11-29 00:05:00.000";
    let device = device(
        "2026-11-28 22:00:00.000",
        "2026-11-29 02:00:00.000",
        Vec::new(),
        maps,
    );
    let output = rows(&setup_summaries(start, end), device);
    assert_eq!(output.len(), 3);
    output
}

fn no_map_metrics(row: &NightRow) {
    assert_eq!(
        (row.kf_loaded, row.mp_loaded, row.fov_first),
        (None, None, None)
    );
    assert_eq!(
        (row.kf_saved, row.mp_saved, row.fov_last),
        (None, None, None)
    );
}

#[test]
fn saved_only_setup_records_verify_only_the_map_they_match() {
    let new_created = "2026-11-29 00:00:30.000";
    let output = setup_output(vec![map_record(Some(new_created), None, true)]);
    assert_eq!(output[0].map_check, MapCheck::HubOnly);
    assert_eq!(output[0].excluded, Some(Exclusion::Unverified));
    no_map_metrics(&output[0]);
    let new = &output[2];
    assert_eq!(new.map_check, MapCheck::Matched);
    assert_eq!(new.map_created_tracker, Some(at(new_created)));
    assert!(new.comparable);
    assert_eq!(
        (new.kf_loaded, new.mp_loaded, new.fov_first),
        (None, None, None)
    );
    assert_eq!(
        (new.kf_saved, new.mp_saved, new.fov_last),
        (Some(112), Some(854), Some(72.0))
    );
    assert!(output.iter().all(|row| row.role == Some(MapRole::Client)));
}

#[test]
fn unplaced_nonmatching_records_never_make_a_setup_row_mismatched() {
    let old = map_record(Some(OLD_TRACKER), None, true);
    let new = map_record(Some("2026-11-29 00:00:30.000"), None, true);
    let mut unrelated = map_record(Some("2026-11-20 00:00:00.000"), None, true);
    unrelated.saved.as_mut().unwrap().kf = 999;
    let output = setup_output(vec![old, unrelated.clone(), new]);
    assert_eq!(output[0].map_check, MapCheck::Matched);
    assert_eq!(output[2].map_check, MapCheck::Matched);
    assert_eq!(output[0].kf_saved, Some(112));
    assert_eq!(output[2].kf_saved, Some(112));

    let output = setup_output(vec![unrelated]);
    for row in [&output[0], &output[2]] {
        assert_eq!(row.map_check, MapCheck::HubOnly);
        assert_eq!(row.excluded, Some(Exclusion::Unverified));
        no_map_metrics(row);
    }
}

#[test]
fn the_earliest_placed_bad_creation_time_wins_independently_of_record_order() {
    let first_bad = "2026-11-25 21:45:04.000";
    let second_bad = "2026-11-25 22:00:05.001";
    let mut maps = vec![
        map_record(Some(first_bad), Some("2026-11-28 23:30:00.000"), true),
        map_record(Some(second_bad), Some("2026-11-28 22:30:00.000"), true),
        map_record(Some(OLD_TRACKER), None, true),
    ];
    let output = setup_output(maps.clone());
    assert_eq!(output[0].map_check, MapCheck::Mismatch);
    assert_eq!(output[0].map_created_tracker, Some(at(first_bad)));
    assert_eq!(output[0].excluded, Some(Exclusion::MapMismatch));
    assert!(!output[0].comparable);
    no_map_metrics(&output[0]);
    maps.reverse();
    assert_eq!(setup_output(maps), output);
}

#[test]
fn overlapping_map_windows_ignore_ambiguous_records_even_when_placed() {
    let old_hub = "2026-11-28 22:00:00.000";
    let new_hub = "2026-11-28 22:06:00.000";
    let created = "2026-11-28 21:55:00.000";
    for same_created in [false, true] {
        let summary = summaries(&[
            map_interval(
                FIRST_DAY,
                "2026-11-28 22:03:00.000",
                MapState::Ready,
                Some(old_hub),
            ),
            map_interval("2026-11-28 22:03:00.000", new_hub, MapState::Building, None),
            map_interval(
                new_hub,
                LAST_DAY,
                MapState::Ready,
                Some(if same_created { old_hub } else { new_hub }),
            ),
        ]);
        for loaded_at in [None, Some("2026-11-28 22:07:00.000")] {
            let output = rows(
                &summary,
                device(
                    old_hub,
                    "2026-11-28 22:10:00.000",
                    Vec::new(),
                    vec![map_record(Some(created), loaded_at, true)],
                ),
            );
            assert_eq!(output.len(), 3);
            for index in [0, 2] {
                let row = &output[index];
                let matched = same_created && (loaded_at.is_none() || index == 2);
                assert_eq!(
                    row.map_check,
                    if matched {
                        MapCheck::Matched
                    } else {
                        MapCheck::HubOnly
                    }
                );
                assert_eq!(row.comparable, matched);
                assert_eq!(row.map_created_tracker, matched.then(|| at(created)));
                assert_eq!(row.excluded, (!matched).then_some(Exclusion::Unverified));
                if matched {
                    assert_eq!(row.kf_saved, Some(112));
                } else {
                    no_map_metrics(row);
                }
            }
            no_map_metrics(&output[1]);
        }
    }
}

#[test]
fn read_times_outside_the_night_are_ignored_including_role_and_metrics() {
    for outside in ["2026-11-28 11:59:59.999", "2026-11-29 12:00:00.000"] {
        let mut inside = map_record(Some(OLD_TRACKER), Some("2026-11-28 13:00:00.000"), false);
        inside.session = 947;
        inside.role = None;
        let outside = map_record(Some("2026-11-20 00:00:00.000"), Some(outside), true);
        // The used SLAM read precedes all CSV observations. Its timestamp,
        // rather than either module's session counter, determines placement.
        let device = device(
            "2026-11-28 22:00:00.000",
            "2026-11-29 02:00:00.000",
            Vec::new(),
            vec![outside, inside],
        );
        let output = rows(&steady_summaries(), device);
        assert_eq!(output.len(), 1);
        assert_eq!(output[0].map_check, MapCheck::Matched);
        assert_eq!(output[0].map_created_tracker, Some(at(OLD_TRACKER)));
        assert_eq!(output[0].role, None);
        assert_eq!(output[0].kf_loaded, Some(110));
        assert_eq!(output[0].kf_saved, None);
    }
}

#[test]
fn a_record_without_a_creation_time_cannot_supply_metrics_or_invalidate_a_match() {
    let mut unknown = map_record(None, Some("2026-11-28 22:30:00.000"), true);
    unknown.loaded.as_mut().unwrap().kf = 999;
    unknown.saved.as_mut().unwrap().kf = 999;
    unknown.fov_first = Some(99.0);
    unknown.fov_last = Some(99.0);
    let good = map_record(Some(OLD_TRACKER), Some("2026-11-28 23:00:00.000"), true);
    let device = device(
        "2026-11-28 22:00:00.000",
        "2026-11-29 02:00:00.000",
        Vec::new(),
        vec![unknown, good],
    );
    let output = rows(&steady_summaries(), device);
    assert_eq!(output[0].map_check, MapCheck::Matched);
    assert_eq!(
        (output[0].kf_loaded, output[0].kf_saved),
        (Some(110), Some(112))
    );
    assert_eq!(
        (output[0].fov_first, output[0].fov_last),
        (Some(65.0), Some(72.0))
    );
}

#[test]
fn metrics_choose_first_read_and_last_save_by_time_not_session_or_output_order() {
    let mut early = map_record(Some(OLD_TRACKER), Some("2026-11-28 22:30:00.000"), true);
    early.session = 500;
    early.saved.as_mut().unwrap().order = 999;
    let mut late = map_record(Some(OLD_HUB), Some("2026-11-29 01:00:00.000"), true);
    late.session = 0;
    late.loaded.as_mut().unwrap().kf = 220;
    late.loaded.as_mut().unwrap().mp = 1730;
    late.saved.as_mut().unwrap().kf = 222;
    late.saved.as_mut().unwrap().mp = 1740;
    late.saved.as_mut().unwrap().order = 1;
    late.fov_first = Some(75.0);
    late.fov_last = Some(85.0);
    for maps in [
        vec![late.clone(), early.clone()],
        vec![early.clone(), late.clone()],
    ] {
        let device = device(
            "2026-11-28 22:00:00.000",
            "2026-11-29 02:00:00.000",
            Vec::new(),
            maps,
        );
        let output = rows(&steady_summaries(), device);
        let row = &output[0];
        assert_eq!(row.map_check, MapCheck::Matched);
        assert_eq!(row.map_created_tracker, Some(at(OLD_HUB)));
        assert_eq!(
            (row.kf_loaded, row.mp_loaded, row.fov_first),
            (Some(110), Some(865), Some(65.0))
        );
        assert_eq!(
            (row.kf_saved, row.mp_saved, row.fov_last),
            (Some(222), Some(1740), Some(85.0))
        );
    }
}

#[test]
fn a_missing_read_time_nulls_only_its_own_metric_group() {
    let dated = map_record(Some(OLD_TRACKER), Some("2026-11-28 22:00:00.000"), true);
    let saved_only = map_record(Some(OLD_TRACKER), None, true);
    let mut loaded_only = map_record(Some(OLD_TRACKER), None, false);
    loaded_only.loaded = Some(MapCounts {
        kf: 999,
        mp: 999,
        at: None,
    });
    for (extra, missing_loaded) in [(saved_only, false), (loaded_only, true)] {
        let device = device(
            "2026-11-28 22:00:00.000",
            "2026-11-29 02:00:00.000",
            Vec::new(),
            vec![dated.clone(), extra],
        );
        let output = rows(&steady_summaries(), device);
        let row = &output[0];
        assert_eq!(row.map_check, MapCheck::Matched);
        if missing_loaded {
            assert_eq!(
                (row.kf_loaded, row.mp_loaded, row.fov_first),
                (None, None, None)
            );
            assert_eq!(
                (row.kf_saved, row.mp_saved, row.fov_last),
                (Some(112), Some(854), Some(72.0))
            );
        } else {
            assert_eq!(
                (row.kf_loaded, row.mp_loaded, row.fov_first),
                (Some(110), Some(865), Some(65.0))
            );
            assert_eq!(
                (row.kf_saved, row.mp_saved, row.fov_last),
                (None, None, None)
            );
        }
    }
}

#[test]
fn tied_read_times_do_not_invent_a_metric_order() {
    for both_saved in [false, true] {
        for difference in ["count", "fov", "missing_fov"] {
            let first = map_record(Some(OLD_TRACKER), Some("2026-11-28 22:00:00.000"), true);
            let mut second = first.clone();
            if difference == "count" {
                second.loaded.as_mut().unwrap().kf = 999;
                second.saved.as_mut().unwrap().kf = 999;
            } else {
                let fov = (difference == "fov").then_some(99.0);
                second.fov_first = fov;
                second.fov_last = fov;
            }
            if !both_saved {
                second.saved = None;
            }
            let device = device(
                "2026-11-28 22:00:00.000",
                "2026-11-29 02:00:00.000",
                Vec::new(),
                vec![first, second],
            );
            let output = rows(&steady_summaries(), device);
            assert_eq!(output[0].map_check, MapCheck::Matched);
            assert_eq!(
                (
                    output[0].kf_loaded,
                    output[0].mp_loaded,
                    output[0].fov_first
                ),
                (None, None, None)
            );
            if both_saved {
                no_map_metrics(&output[0]);
            } else {
                assert_eq!(
                    (output[0].kf_saved, output[0].mp_saved, output[0].fov_last),
                    (Some(112), Some(854), Some(72.0))
                );
            }
        }
    }
}

#[test]
fn tied_metric_values_are_used_despite_different_session_role_and_save_order() {
    let first = map_record(Some(OLD_TRACKER), Some("2026-11-28 22:00:00.000"), true);
    let mut second = first.clone();
    second.session = 901;
    second.role = Some(MapRole::Host);
    second.saved.as_mut().unwrap().order = 999;
    let mut maps = vec![first, second];
    let make_rows = |maps| {
        rows(
            &steady_summaries(),
            device(
                "2026-11-28 22:00:00.000",
                "2026-11-29 02:00:00.000",
                Vec::new(),
                maps,
            ),
        )
    };
    let output = make_rows(maps.clone());
    assert_eq!(output[0].map_check, MapCheck::Matched);
    assert_eq!(output[0].role, Some(MapRole::Client));
    assert_eq!(
        (
            output[0].kf_loaded,
            output[0].mp_loaded,
            output[0].fov_first
        ),
        (Some(110), Some(865), Some(65.0))
    );
    assert_eq!(
        (output[0].kf_saved, output[0].mp_saved, output[0].fov_last),
        (Some(112), Some(854), Some(72.0))
    );
    maps.reverse();
    assert_eq!(make_rows(maps), output);
}

#[test]
fn a_read_placed_during_building_cannot_verify_the_later_ready_row() {
    let output = setup_output(vec![map_record(
        Some("2026-11-29 00:00:30.000"),
        Some("2026-11-29 00:02:00.000"),
        true,
    )]);
    assert_eq!(output[0].map_check, MapCheck::HubOnly);
    assert_eq!(output[2].map_check, MapCheck::HubOnly);
    assert_eq!(output[2].excluded, Some(Exclusion::Unverified));
    assert!(output.iter().all(|row| row.role == Some(MapRole::Client)));
    for row in &output {
        no_map_metrics(row);
    }
}

#[test]
fn timeless_records_on_a_stable_night_are_placed_only_in_the_last_ready_row() {
    let mut summaries = steady_summaries();
    let observed = at("2026-11-28 23:00:00.000");
    summaries[0].observed_until = observed;
    summaries[0].map_intervals[0].to = observed;
    let mut record = map_record(Some(OLD_TRACKER), None, false);
    record.loaded = Some(MapCounts {
        kf: 110,
        mp: 865,
        at: None,
    });
    let device = device(
        "2026-11-28 22:00:00.000",
        "2026-11-29 02:00:00.000",
        Vec::new(),
        vec![record],
    );
    let output = rows(&summaries, device);
    assert_eq!(output.len(), 3);
    assert_eq!(output[0].map_check, MapCheck::HubOnly);
    no_map_metrics(&output[0]);
    assert_eq!(output[1].excluded, Some(Exclusion::NoSummary));
    assert_eq!(output[2].map_check, MapCheck::Matched);
    assert_eq!(output[2].kf_loaded, Some(110));
}

#[test]
fn a_read_placed_in_no_summary_does_not_verify_the_other_ready_interval() {
    let device = device(
        "2026-11-28 22:00:00.000",
        "2026-11-29 02:00:00.000",
        Vec::new(),
        vec![map_record(
            Some(OLD_TRACKER),
            Some("2026-11-29 01:00:00.000"),
            true,
        )],
    );
    let output = rows(&steady_summaries()[..1], device);
    assert_eq!(output.len(), 2);
    assert_eq!(output[0].map_check, MapCheck::HubOnly);
    assert_eq!(output[1].excluded, Some(Exclusion::NoSummary));
    assert!(output.iter().all(|row| row.role == Some(MapRole::Client)));
    for row in &output {
        no_map_metrics(row);
    }
}
