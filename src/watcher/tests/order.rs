use super::*;

const DISCONNECT: i64 = 40_000;
const DEADLINE: i64 = 45_000;
const SERVER_AFTER: i64 = 46_000;
const DRIVER_HIGH: i64 = 47_000;

fn before_disconnect(source: &Source) {
    source.append(
        SERVER,
        &(line(0, "Tracker Server Starts.")
            + &add(1_000, 1)
            + &line(39_000, "server before disconnect")),
    );
}

fn disconnect_and_following_row(source: &Source) {
    source.append(
        SERVER,
        &(line(
            DISCONNECT,
            "Remove tracker (1), connection type: 1, power state:11",
        ) + &line(SERVER_AFTER, "server after deadline")),
    );
}

fn assert_r4_result(detections: &[Detection], summaries: &[Summary], regressions: u64, r4: u64) {
    let raised: Vec<_> = detections
        .iter()
        .filter(|event| event.step == Step::Raised && event.rule == RuleId::R4)
        .map(|event| event.at)
        .collect();
    assert_eq!(
        raised,
        if r4 == 1 {
            vec![time(DEADLINE)]
        } else {
            Vec::new()
        }
    );
    let summary = summaries
        .iter()
        .find(|day| day.date == "2026-11-28")
        .expect("the server's day must be summarized");
    assert_eq!(summary.source.driver.time_regressions, regressions);
    assert_eq!(summary.source.driver.late, 0);
    assert_eq!(summary.detections.r4, r4);
    assert_eq!(summary.faults.unexpected_disconnects, r4);
    let power_offs: u64 = summary.trackers.iter().map(|row| row.power_offs).sum();
    assert_eq!(power_offs, 1 - r4);
}

#[test]
fn watcher_and_replay_agree_with_in_order_and_rolled_back_notices() {
    let config = WatchConfig::default();
    for rollback in [false, true] {
        let source = Source::default();
        before_disconnect(&source);
        source.append(DRIVER, &line(20_000, "driver before disconnect"));
        let mut watcher = Watcher::new(config.clone());
        assert!(!watcher.poll(&source, time(39_000), None).catching_up);
        disconnect_and_following_row(&source);
        let held = watcher.poll(&source, time(SERVER_AFTER), None);
        assert!(detections(&held).is_empty());
        assert_eq!(watcher.now(), Some(time(DEADLINE)));
        assert_eq!(watcher.stats().server.lines, 4);

        let notice = shutdown_notice(DISCONNECT);
        let checkpoint = line(DRIVER_HIGH, "driver beyond deadline");
        let batch = if rollback {
            checkpoint + &notice
        } else {
            notice + &checkpoint
        };
        source.append(DRIVER, &batch);
        let released = watcher.poll(&source, time(DRIVER_HIGH), None);
        let live = detections(&released);
        assert_eq!(watcher.now(), Some(time(SERVER_AFTER)));
        assert_eq!(watcher.stats().driver.lines, 3);
        let expected = u64::from(rollback);
        assert_r4_result(&live, &watcher.open_summaries(), expected, expected);
        let replay = source.replay_result(&config);
        assert_r4_result(&replay.detections, &replay.summaries, expected, expected);
    }
}

#[test]
fn rotation_carries_driver_order_across_files_before_releasing_the_server() {
    let config = WatchConfig::default();
    let source = Source::default();
    before_disconnect(&source);
    disconnect_and_following_row(&source);
    // The previous day's driver file still contains a record after midnight.
    source.append(PRIOR_DRIVER, &line(DRIVER_HIGH, "old file's last record"));
    source.append(DRIVER, &shutdown_notice(DISCONNECT));
    let mut watcher = Watcher::new(config.clone());
    let now = time(DRIVER_HIGH);
    // Read both generations at the same wall tick before delivering their queued records.
    assert!(watcher.follower.poll(&source, now, None).unwrap());
    assert!(!watcher.follower.poll(&source, now, None).unwrap());
    let mut notice_seen = false;
    let mut diagnostics = Vec::new();
    while let Some(event) = watcher
        .follower
        .next_event(now, watcher.engine.driver_needed_through())
    {
        if let FollowEvent::Record {
            record,
            position,
            late,
        } = event
        {
            match (record.file, record.at()) {
                (FileKind::Driver, Some(at)) if at == time(DISCONNECT) => {
                    assert_eq!(record.order_at(), Some(time(DRIVER_HIGH)));
                    assert!(!late);
                    notice_seen = true;
                }
                (FileKind::Server, Some(at)) if at == time(SERVER_AFTER) => {
                    assert!(notice_seen);
                }
                _ => {}
            }
            watcher.record(record, position.as_ref(), late, now, &mut diagnostics);
        }
    }
    assert_eq!(watcher.now(), Some(time(SERVER_AFTER)));
    let live: Vec<_> = watcher
        .engine
        .drain()
        .into_iter()
        .filter_map(|output| match output {
            Output::Detection(detection) => Some(detection),
            _ => None,
        })
        .collect();
    assert_r4_result(&live, &watcher.open_summaries(), 1, 1);
    let replay = source.replay_result(&config);
    assert_r4_result(&replay.detections, &replay.summaries, 1, 1);
}

#[test]
fn a_server_rollback_counts_without_rewinding_engine_time() {
    let config = WatchConfig::default();
    let source = Source::default();
    source.append(
        SERVER,
        &(line(DRIVER_HIGH, "higher timestamp") + &line(DISCONNECT, "clock rolled back")),
    );
    let mut watcher = Watcher::new(config.clone());
    watcher.poll(&source, time(DRIVER_HIGH), None);
    let replay = source.replay_result(&config);
    assert_eq!(watcher.now(), Some(time(DRIVER_HIGH)));
    assert_eq!(replay.snapshot.at, time(DRIVER_HIGH));
    assert_eq!(watcher.stats().time_regressions, 1);
    assert_eq!(replay.stats.time_regressions, 1);
    assert_eq!(watcher.open_summaries()[0].source.time_regressions, 1);
    assert_eq!(replay.summaries[0].source.time_regressions, 1);
}

#[test]
fn a_real_reread_resets_stream_maxima_to_match_a_fresh_watcher() {
    let config = WatchConfig::default();
    let source = Source::default();
    before_disconnect(&source);
    disconnect_and_following_row(&source);
    source.append(
        DRIVER,
        &line(
            70_000,
            "the old generation contains a single much later record with a different prefix",
        ),
    );
    let mut watcher = Watcher::new(config.clone());
    let initial = watcher.poll(&source, time(70_000), None);
    assert_r4_result(&detections(&initial), &watcher.open_summaries(), 0, 1);

    source.replace(
        DRIVER,
        shutdown_notice(DISCONNECT) + &line(DRIVER_HIGH, "driver beyond deadline"),
    );
    let rebuilt = watcher.poll(&source, time(70_000), None);
    assert!(
        rebuilt
            .summaries
            .iter()
            .any(|write| matches!(write, SummaryWrite::BeforeRebuild(_)))
    );
    let mut fresh = Watcher::new(config.clone());
    let initial = fresh.poll(&source, time(70_000), None);
    assert_eq!(watcher.snapshot(), fresh.snapshot());
    assert_r4_result(&detections(&rebuilt), &watcher.open_summaries(), 0, 0);
    assert_r4_result(&detections(&initial), &fresh.open_summaries(), 0, 0);
    let replay = source.replay_result(&config);
    assert_r4_result(&replay.detections, &replay.summaries, 0, 0);
}
