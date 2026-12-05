use super::*;
use crate::event::{MapCreationKind, PoseStatus};
use crate::rules::{RuleId, Step};
use crate::tracker::{Serial, TrackerKey};

fn timed(ms: i64, event: Event) -> Timed {
    Timed {
        at: LogTime(ms),
        offset: UtcOffset(0),
        event,
    }
}

fn add(key: u16) -> Event {
    Event::TrackerAdded {
        tracker: TrackerKey(key),
        usb: false,
    }
}

fn remove(key: u16) -> Event {
    Event::TrackerRemoved {
        tracker: TrackerKey(key),
        usb: false,
    }
}

fn link(key: u16) -> Event {
    Event::ClientLink {
        tracker: TrackerKey(key),
        connected: true,
    }
}

fn tracking(key: u16) -> Event {
    Event::Pose {
        tracker: TrackerKey(key),
        status: PoseStatus::Ok,
    }
}

fn detections(engine: &mut Engine) -> Vec<Detection> {
    engine
        .drain()
        .into_iter()
        .filter_map(|output| match output {
            Output::Detection(detection) => Some(detection),
            Output::Notice(_) | Output::DayClosed(_) => None,
        })
        .collect()
}

#[test]
fn summaries_count_handed_off_pushes_and_keep_the_run_total_after_rebuild() {
    let mut config = EngineConfig::default();
    config.rules.r2.wait_s = 1;
    let mut engine = Engine::new(config);
    engine.apply(timed(0, add(1)));
    engine.apply(timed(1, link(1)));
    engine.advance_to(LogTime(1_002));
    assert_eq!(engine.open_summaries()[0].pushes, 0);
    assert_eq!(detections(&mut engine).len(), 1);
    assert_eq!(engine.open_summaries()[0].pushes, 1);

    engine.rebuild();
    engine.set_hub_down(true);
    engine.apply(timed(0, add(1)));
    engine.apply(timed(1, link(1)));
    engine.advance_to(LogTime(1_002));
    assert_eq!(detections(&mut engine).len(), 1);
    let summaries = engine.open_summaries();
    assert_eq!(summaries[0].detections.r2, 1);
    assert_eq!(summaries[0].pushes, 1);
}

#[test]
fn summary_deadline_includes_rule_windows_and_map_wait() {
    let offset = UtcOffset(540);
    let midnight = LogTime::from_local(
        LogDate {
            year: 2026,
            month: 11,
            day: 29,
        },
        0,
        0,
        0,
        0,
        offset,
    )
    .unwrap();
    for (configured, notice, burst, server, r5, map_wait, expected) in [
        (10, 2, 3, 4, 5, 0, 10),
        (1, 6, 3, 4, 5, 0, 6),
        (1, 2, 7, 4, 5, 0, 7),
        (1, 2, 3, 8, 5, 0, 8),
        (1, 2, 3, 4, 9, 0, 9),
        (1, 2, 3, 4, 5, 10, 11),
        (10, 2, 3, 4, 5, 10, 11),
        (20, 2, 3, 4, 5, 10, 20),
    ] {
        let mut cfg = EngineConfig::default();
        cfg.summary.finalize_delay_s = configured;
        cfg.summary.map_time_wait_s = map_wait;
        cfg.rules.r4.notice_after_s = notice;
        cfg.rules.r4.burst_s = burst;
        cfg.rules.r4.server_s = server;
        cfg.rules.r5.wait_s = r5;
        let mut engine = Engine::new(cfg);
        engine.apply(Timed {
            at: LogTime(midnight.0 - 1),
            offset,
            event: add(1),
        });

        let cutoff = LogTime(midnight.0 + expected * 1_000);
        assert_eq!(engine.next_deadline(), Some(LogTime(cutoff.0 + 1)));
        engine.advance_to(LogTime(cutoff.0 - 1));
        assert!(engine.drain().is_empty());
        engine.advance_to(cutoff);
        assert!(engine.drain().is_empty());
        engine.advance_to(LogTime(cutoff.0 + 1));
        let [Output::DayClosed(closed)]: [Output; 1] = engine.drain().try_into().unwrap() else {
            panic!("expected one closed day")
        };
        assert_eq!(closed.observed_until, "2026-11-28 23:59:59.999");
        assert!(closed.is_final);
        assert!(engine.open_summaries().is_empty());
        assert_eq!(engine.next_deadline(), None);
        engine.advance_to(LogTime(cutoff.0 + 2));
        assert!(engine.drain().is_empty());
    }
}

#[test]
fn rereading_the_previous_day_restores_the_map_summary() {
    let offset = UtcOffset(540);
    let day = LogDate {
        year: 2026,
        month: 11,
        day: 28,
    };
    let midnight = LogTime::from_local(day, 0, 0, 0, 0, offset).unwrap();
    let creation = LogTime(midnight.0 - 5_000);
    let previous_file = [
        Timed {
            at: LogTime(midnight.0 - 20_000),
            offset,
            event: Event::MapCreation {
                kind: MapCreationKind::Start,
            },
        },
        Timed {
            at: LogTime(creation.0 + 23),
            offset,
            event: Event::MapCreation {
                kind: MapCreationKind::End,
            },
        },
        Timed {
            at: LogTime(creation.0 + 24),
            offset,
            event: Event::MapCreationTime { at: Some(creation) },
        },
    ];
    let next_file_start = LogTime(midnight.0 + 30_000);

    let mut continuous = Engine::new(EngineConfig::default());
    for row in previous_file.iter().cloned() {
        continuous.apply(row);
    }
    continuous.advance_to(midnight);
    continuous.note_line_at(
        FileKind::Server,
        Some((next_file_start, offset)),
        LineQuality::Other,
    );

    let mut restarted = Engine::new(EngineConfig::default());
    for row in previous_file {
        restarted.apply(row);
    }
    restarted.note_line_at(
        FileKind::Server,
        Some((next_file_start, offset)),
        LineQuality::Other,
    );

    let current_map = |engine: &Engine| {
        engine
            .open_summaries()
            .into_iter()
            .find(|summary| summary.date == "2026-11-28")
            .expect("current day's summary")
            .map
    };
    let carried = current_map(&continuous);
    assert_eq!(current_map(&restarted), carried);
    assert_eq!(carried.created_at.as_deref(), Some("2026-11-27 23:59:55"));
    assert_eq!(carried.age_days, Some(1));
    assert_eq!((carried.starts, carried.setups, carried.cancels), (0, 0, 0));
    let [interval] = carried.intervals.as_slice() else {
        panic!("one carried interval")
    };
    assert_eq!(interval.from, "2026-11-28 00:00:00.000");
    assert_eq!(interval.state, crate::summary::MapState::Ready);
    assert_eq!(interval.created_at, carried.created_at);
}

#[test]
fn cutoff_row_finishes_interval_before_freezing_event_facts() {
    for (clock_cutoff, delay_ms, unobserved_s) in
        [(false, 0, 600.0), (true, 0, 600.0), (false, 1, 600.001)]
    {
        let mut engine = Engine::new(EngineConfig::default());
        engine.apply(timed(DAY_MS - 1_000, add(1)));
        let cutoff = DAY_MS + 600_000;
        if clock_cutoff {
            engine.advance_to(LogTime(cutoff));
        }
        assert!(engine.drain().is_empty());

        let serial = Serial("SYNTHETIC-A".to_owned());
        engine.apply(timed(
            cutoff + delay_ms,
            Event::SerialKnown {
                tracker: TrackerKey(1),
                serial: serial.clone(),
                hub_number: None,
                firmware: None,
            },
        ));
        let [Output::DayClosed(closed)]: [Output; 1] = engine.drain().try_into().unwrap() else {
            panic!("expected one closed prior day")
        };
        assert_eq!(closed.observed_until, "1970-01-02 00:00:00.000");
        assert_eq!(closed.unobserved_s, 86_400.0);
        assert_eq!(closed.trackers[0].serial, None);
        assert_eq!(closed.source.lines, 1);
        let [current]: [Summary; 1] = engine.open_summaries().try_into().unwrap();
        assert_eq!(
            current.trackers[0].serial.as_deref(),
            Some(serial.0.as_str())
        );
        assert_eq!(current.unobserved_s, unobserved_s);
    }
}

#[test]
fn server_row_does_not_reopen_day_already_closed_by_the_clock() {
    let mut engine = Engine::new(EngineConfig::default());
    let last = LogTime(DAY_MS - 60_000);
    let first = LogTime(DAY_MS + 600_001);
    engine.note_line(FileKind::Server, Some(last), LineQuality::Other);

    engine.advance_to(first);
    let [Output::DayClosed(prior)]: [Output; 1] = engine.drain().try_into().unwrap() else {
        panic!("expected one closed prior day")
    };
    assert_eq!(prior.observed_until, "1970-01-01 23:59:00.000");
    assert_eq!(prior.unobserved_s, 86_340.0);

    engine.note_line(FileKind::Server, Some(first), LineQuality::Other);
    assert!(engine.drain().is_empty());
    let [current]: [Summary; 1] = engine.open_summaries().try_into().unwrap();
    assert_eq!(current.observed_until, "1970-01-02 00:10:00.001");
    assert_eq!(current.unobserved_s, 600.001);
}

#[test]
fn eof_closes_prior_day_without_firing_timers_or_moving_observed_time() {
    let mut engine = Engine::new(EngineConfig::default());
    engine.apply(timed(DAY_MS - 20, add(1)));
    engine.apply(timed(DAY_MS - 10, tracking(1)));
    engine.apply(timed(
        DAY_MS - 1,
        Event::Pose {
            tracker: TrackerKey(1),
            status: PoseStatus::Lost,
        },
    ));
    engine.note_line(
        FileKind::Server,
        Some(LogTime(DAY_MS + 1)),
        LineQuality::Other,
    );

    engine.finish_summaries();
    assert_eq!(engine.now(), Some(LogTime(DAY_MS + 1)));
    let [Output::DayClosed(prior)]: [Output; 1] = engine.drain().try_into().unwrap() else {
        panic!("expected one closed prior day")
    };
    assert_eq!(prior.trackers[0].losses, 1);
    assert_eq!(prior.trackers[0].long_losses, 0);
    assert_eq!(engine.stats().long_losses, 0);
    let [current]: [Summary; 1] = engine.open_summaries().try_into().unwrap();
    assert_eq!(current.observed_until, "1970-01-02 00:00:00.001");
    assert!(!current.is_final);

    // Maturation after finalization survives only in the overall count.
    engine.advance_to(LogTime(DAY_MS + 60_000));
    assert_eq!(engine.stats().long_losses, 1);
    assert_eq!(engine.open_summaries()[0].trackers[0].long_losses, 0);
    engine.finish_summaries();
    assert!(engine.drain().is_empty());
}

#[test]
fn orders_equal_deadlines_by_rule_and_tracker() {
    let mut cfg = EngineConfig::default();
    cfg.rules.r2.wait_s = 1;
    cfg.rules.r3.wait_s = 1;
    let mut engine = Engine::new(cfg);
    for key in [1, 2, 3] {
        engine.apply(timed(0, add(key)));
    }
    engine.apply(timed(1_000, link(2)));
    engine.apply(timed(1_000, link(1)));
    engine.apply(timed(
        1_000,
        Event::HostAssigned {
            tracker: TrackerKey(3),
        },
    ));
    assert_eq!(engine.next_deadline(), Some(LogTime(2_000)));
    engine.advance_to(LogTime(2_000));
    assert!(engine.drain().is_empty());
    engine.advance_to(LogTime(2_001));
    let raised: Vec<_> = detections(&mut engine)
        .into_iter()
        .map(|d| (d.at, d.rule, d.tracker, d.step))
        .collect();
    assert_eq!(
        raised,
        [
            (
                LogTime(2_000),
                RuleId::R2,
                Some(TrackerKey(1)),
                Step::Raised
            ),
            (
                LogTime(2_000),
                RuleId::R2,
                Some(TrackerKey(2)),
                Step::Raised
            ),
            (
                LogTime(2_000),
                RuleId::R3,
                Some(TrackerKey(3)),
                Step::Raised
            ),
        ]
    );
}

#[test]
fn watcher_ticks_and_replay_agree_at_timer_boundaries() {
    for late in [0, 1] {
        let inputs = [
            timed(0, add(1)),
            timed(0, add(2)),
            timed(0, link(1)),
            timed(30_000 + late, tracking(1)),
            timed(40_000, remove(2)),
            timed(45_000 + late, Event::ServerStarted),
            timed(46_000, add(3)),
        ];
        let mut replay = Engine::new(EngineConfig::default());
        let mut watcher = Engine::new(EngineConfig::default());
        let mut tick = 0;
        for event in inputs {
            while tick <= event.at.0 {
                watcher.advance_to(LogTime(tick));
                tick += 500;
            }
            replay.apply(event.clone());
            watcher.apply(event);
        }
        let replay_detections = detections(&mut replay);
        assert_eq!(replay_detections, detections(&mut watcher));
        assert_eq!(replay.stats(), watcher.stats());
        let raised: Vec<_> = replay_detections
            .iter()
            .filter(|d| d.step == Step::Raised)
            .map(|d| (d.rule, d.at))
            .collect();
        if late == 0 {
            assert!(raised.is_empty());
        } else {
            assert_eq!(
                raised,
                [(RuleId::R2, LogTime(30_000)), (RuleId::R4, LogTime(45_000))]
            );
        }
    }
}

#[test]
fn standby_then_apf_and_disconnect_has_no_r4_r5_or_push() {
    for host in [false, true] {
        for exclude_power_off in [false, true] {
            for apf in [false, true] {
                let mut cfg = EngineConfig::default();
                cfg.rules.r4.exclude_power_off = exclude_power_off;
                cfg.rules.r5.enabled = true;
                cfg.rules.r5.wait_s = 2;
                let mut engine = Engine::new(cfg);
                engine.apply(timed(0, add(1)));
                engine.apply(timed(
                    10,
                    if host {
                        Event::HostAssigned {
                            tracker: TrackerKey(1),
                        }
                    } else {
                        link(1)
                    },
                ));
                engine.apply(timed(20, tracking(1)));
                engine.apply(timed(
                    39_000,
                    Event::Pose {
                        tracker: TrackerKey(1),
                        status: PoseStatus::Lost,
                    },
                ));
                assert!(engine.drain().is_empty());
                engine.apply(timed(
                    40_000,
                    Event::Standby {
                        tracker: TrackerKey(1),
                    },
                ));
                assert!(engine.snapshot().trackers[0].standby);
                if apf {
                    engine.apply(timed(
                        40_250,
                        Event::PowerOffNotice {
                            tracker: TrackerKey(1),
                        },
                    ));
                }
                engine.apply(timed(40_251, remove(1)));
                engine.advance_to(LogTime(100_000));
                assert!(engine.drain().is_empty());
                assert_eq!(engine.stats().power_offs, 0);
            }
        }
    }
}

#[test]
fn standby_ends_raised_loss_without_push_and_blocks_new_watches() {
    let mut cfg = EngineConfig::default();
    cfg.rules.r2.wait_s = 1;
    cfg.rules.r3.wait_s = 1;
    cfg.rules.r3.clients = true;
    cfg.rules.r5.enabled = true;
    cfg.rules.r5.wait_s = 1;
    let mut engine = Engine::new(cfg);
    engine.apply(timed(0, add(1)));
    engine.apply(timed(10, tracking(1)));
    engine.apply(timed(
        20,
        Event::Pose {
            tracker: TrackerKey(1),
            status: PoseStatus::Lost,
        },
    ));
    engine.advance_to(LogTime(1_021));
    let initial = engine.drain();
    assert!(initial.iter().any(|output| matches!(
        output,
        Output::Detection(Detection {
            rule: RuleId::R5,
            step: Step::Raised,
            ..
        })
    )));
    engine.apply(timed(
        1_100,
        Event::Standby {
            tracker: TrackerKey(1),
        },
    ));
    let ended = engine.drain();
    assert!(ended.iter().any(|output| matches!(
        output,
        Output::Detection(Detection {
            rule: RuleId::R5,
            step: Step::Ended,
            ..
        })
    )));
    assert!(
        ended
            .iter()
            .all(|output| !matches!(output, Output::Notice(notice) if notice.push))
    );
    engine.apply(timed(1_200, link(1)));
    engine.apply(timed(
        1_300,
        Event::HostAssigned {
            tracker: TrackerKey(1),
        },
    ));
    engine.apply(timed(
        1_400,
        Event::Pose {
            tracker: TrackerKey(1),
            status: PoseStatus::Lost,
        },
    ));
    for key in [2, 3] {
        engine.apply(timed(1_500, add(key)));
    }
    for key in [2, 3] {
        engine.apply(timed(
            1_600,
            Event::Standby {
                tracker: TrackerKey(key),
            },
        ));
    }
    engine.apply(timed(1_700, link(2)));
    engine.apply(timed(
        1_700,
        Event::HostAssigned {
            tracker: TrackerKey(3),
        },
    ));
    engine.advance_to(LogTime(100_000));
    assert!(engine.drain().is_empty());
}

#[test]
fn driver_lines_count_their_own_day_without_advancing_or_regressing() {
    let mut engine = Engine::new(EngineConfig::default());
    let first_day = LogDate {
        year: 2026,
        month: 11,
        day: 28,
    };
    let second_day = LogDate {
        day: 29,
        ..first_day
    };
    let offset = UtcOffset(540);
    let midnight = LogTime::from_local(second_day, 0, 0, 0, 0, offset).expect("valid date");
    let start = LogTime(midnight.0 - 60_000);
    let cut = LogTime(midnight.0 - 20_000);
    engine.apply(Timed {
        at: start,
        offset,
        event: add(1),
    });
    engine.apply(Timed {
        at: cut,
        offset,
        event: remove(1),
    });
    engine.note_line_at(
        FileKind::Driver,
        Some((midnight, offset)),
        LineQuality::Other,
    );
    engine.apply(Timed {
        at: LogTime(cut.0 - 1),
        offset,
        event: Event::PowerOffNotice {
            tracker: TrackerKey(1),
        },
    });
    assert_eq!(engine.now(), Some(cut));
    assert_eq!(engine.next_deadline(), Some(LogTime(cut.0 + 5_000)));
    assert_eq!(engine.stats().driver_days[&first_day].lines, 1);
    assert_eq!(engine.stats().driver_days[&second_day].lines, 1);
    assert_eq!(engine.stats().driver_days[&second_day].other, 1);
    assert_eq!(engine.stats().time_regressions, 0);
    assert!(engine.drain().is_empty());
    engine.advance_to(LogTime(cut.0 + 5_001));
    assert_eq!(engine.stats().power_offs, 1);
    assert!(engine.drain().is_empty());
}

#[test]
fn driver_regressions_count_on_content_day_for_events_and_other_lines() {
    let mut engine = Engine::new(EngineConfig::default());
    let midday = LogTime(12 * 60 * 60 * 1_000);
    let midnight = LogTime(DAY_MS);
    let offset = UtcOffset(0);
    let day = midnight.to_local(offset).0;
    engine.apply(timed(midday.0, add(1)));
    engine.note_line_at(
        FileKind::Driver,
        Some((midnight, offset)),
        LineQuality::Other,
    );
    engine.apply_ordered(
        timed(
            midnight.0 - 1,
            Event::PowerOffNotice {
                tracker: TrackerKey(1),
            },
        ),
        midnight,
    );
    engine.note_line_in_file_ordered(
        FileKind::Driver,
        Some(day),
        Some((LogTime(midnight.0 - 2), offset)),
        Some(midnight),
        LineQuality::Other,
    );
    engine.note_line(FileKind::Server, Some(midnight), LineQuality::Other);

    let days = engine.open_summaries();
    assert_eq!(days[0].date, "1970-01-01");
    assert_eq!(days[0].source.driver.time_regressions, 2);
    assert_eq!(days[0].source.driver.late, 0);
    assert_eq!(days[1].date, "1970-01-02");
    assert_eq!(days[1].source.driver.time_regressions, 0);
    assert_eq!(engine.stats().time_regressions, 0);
}

#[test]
fn power_off_retains_the_disconnect_date_across_an_offset_change() {
    let before = UtcOffset(540);
    let after = UtcOffset(600);
    let day = LogDate {
        year: 2026,
        month: 11,
        day: 29,
    };
    let midnight = LogTime::from_local(day, 0, 0, 0, 0, before).unwrap().0;
    let mut engine = Engine::new(EngineConfig::default());
    for (at, offset, event) in [
        (midnight - 60_000, before, add(1)),
        (midnight - 500, before, remove(1)),
        (
            midnight + 100,
            after,
            Event::PowerOffNotice {
                tracker: TrackerKey(1),
            },
        ),
    ] {
        engine.apply(Timed {
            at: LogTime(at),
            offset,
            event,
        });
    }
    engine.note_line_at(
        FileKind::Server,
        Some((LogTime(midnight + 200), after)),
        LineQuality::Other,
    );
    engine.advance_to(LogTime(midnight + 600_001));

    let [Output::DayClosed(closed)]: [Output; 1] = engine.drain().try_into().unwrap() else {
        panic!("expected one closed prior day")
    };
    assert_eq!(closed.date, "2026-11-28");
    assert_eq!(closed.trackers[0].power_offs, 1);
    assert_eq!(engine.stats().power_offs, 1);
    assert!(
        engine.open_summaries()[0]
            .trackers
            .iter()
            .all(|tracker| tracker.power_offs == 0)
    );
}

#[test]
fn driver_watermark_is_earliest_pending_decision_or_end_of_the_local_day() {
    let offset = UtcOffset(540);
    let cutoff = 15 * 60 * 60 * 1_000 - 1;
    for exclude in [true, false] {
        let mut cfg = EngineConfig::default();
        cfg.rules.r4.exclude_power_off = exclude;
        let mut engine = Engine::new(cfg);
        assert_eq!(engine.driver_needed_through(), None);
        for (at, event) in [
            (0, add(1)),
            (0, add(2)),
            (40_000, remove(1)),
            (44_000, remove(2)),
        ] {
            engine.apply(Timed {
                at: LogTime(at),
                offset,
                event,
            });
        }
        assert_eq!(
            engine.driver_needed_through(),
            Some(LogTime(if exclude { 45_000 } else { cutoff }))
        );
        engine.advance_to(LogTime(45_000));
        if exclude {
            assert_eq!(engine.driver_needed_through(), Some(LogTime(45_000)));
        }
        engine.advance_to(LogTime(45_001));
        assert_eq!(
            engine.driver_needed_through(),
            Some(LogTime(if exclude { 49_000 } else { cutoff }))
        );
        engine.advance_to(LogTime(49_001));
        assert_eq!(engine.driver_needed_through(), Some(LogTime(cutoff)));
        engine.apply(Timed {
            at: LogTime(cutoff - 1),
            offset,
            event: add(3),
        });
        engine.apply(Timed {
            at: LogTime(cutoff),
            offset,
            event: remove(3),
        });
        assert_eq!(engine.driver_needed_through(), Some(LogTime(cutoff)));
    }
}

#[test]
fn regressions_use_current_time_and_rebuild_matches_fresh_engine() {
    let mut cfg = EngineConfig::default();
    cfg.rules.r2.wait_s = 1;
    let mut engine = Engine::new(cfg.clone());
    let run = |engine: &mut Engine| {
        engine.apply(timed(5_000, add(1)));
        engine.apply(timed(4_999, link(1)));
        engine.note_line(FileKind::Server, Some(LogTime(4_500)), LineQuality::Other);
        assert_eq!(engine.stats().time_regressions, 2);
        assert_eq!(engine.next_deadline(), Some(LogTime(6_000)));
        engine.advance_to(LogTime(6_001));
    };
    run(&mut engine);
    assert_eq!(engine.detections[0].at, LogTime(6_000));
    engine.rebuild();
    assert_eq!(engine.now(), None);
    assert_eq!(engine.next_deadline(), None);
    assert!(engine.drain().is_empty());
    assert_eq!(engine.stats(), &EngineStats::default());
    let mut fresh = Engine::new(cfg);
    run(&mut engine);
    run(&mut fresh);
    assert_eq!(engine.snapshot(), fresh.snapshot());
    assert_eq!(engine.stats(), fresh.stats());
    assert_eq!(detections(&mut engine), detections(&mut fresh));
}

#[test]
fn ordered_server_record_keeps_stream_time_after_state_rebuild() {
    let mut engine = Engine::new(EngineConfig::default());
    engine.apply(timed(5_000, add(1)));
    engine.rebuild();
    engine.apply_ordered(timed(4_999, add(2)), LogTime(5_000));
    assert_eq!(engine.now(), Some(LogTime(5_000)));
    assert_eq!(engine.stats().time_regressions, 1);
    assert_eq!(engine.open_summaries()[0].source.time_regressions, 1);
}

mod user_power_off {
    use super::*;

    const CUT: i64 = 120_045;
    const DEADLINE: i64 = 125_045;
    const DAY_END: LogTime = LogTime(DAY_MS - 1);

    fn mark(engine: &mut Engine, key: u16, cut: i64, ordered: i64) {
        engine.apply_ordered(
            timed(
                cut,
                Event::UserPowerOff {
                    tracker: TrackerKey(key),
                },
            ),
            LogTime(ordered),
        );
    }

    fn notice(engine: &mut Engine, key: u16, at: i64) {
        engine.apply(timed(
            at,
            Event::PowerOffNotice {
                tracker: TrackerKey(key),
            },
        ));
    }

    fn assert_counts(engine: &mut Engine, power_offs: u64, r4: u64) -> Vec<Detection> {
        assert_eq!(engine.stats().power_offs, power_offs);
        let summaries = engine.open_summaries();
        let rows = || summaries.iter().flat_map(|day| &day.trackers);
        assert_eq!(rows().map(|row| row.power_offs).sum::<u64>(), power_offs);
        assert_eq!(
            rows().map(|row| row.unexpected_disconnects).sum::<u64>(),
            r4
        );
        let raised: Vec<_> = detections(engine)
            .into_iter()
            .filter(|detection| detection.rule == RuleId::R4 && detection.step == Step::Raised)
            .collect();
        assert_eq!(raised.len() as u64, r4);
        raised
    }

    #[test]
    fn settings_power_table_has_the_expected_mark_and_notice_outcomes() {
        // Core inputs represent the marker emitted by the power flow, rather than HID results.
        for (cut, has_notice, mark_order, expected_power, expected_r4) in [
            (CUT, true, Some(CUT), 1, 0),
            (CUT, false, Some(CUT + 15), 1, 0),
            (CUT, true, Some(CUT + 15), 1, 0),
            (CUT, false, Some(CUT), 1, 0),
            (CUT, false, None, 0, 1),
            (CUT, false, None, 0, 1),
            (130_000, false, None, 0, 1),
            (130_000, false, None, 0, 1),
            (130_000, true, None, 1, 0),
            (130_020, false, None, 0, 1),
            (130_045, false, Some(130_045), 1, 0),
            (123_010, false, Some(123_010), 1, 0),
            (123_011, false, None, 0, 1),
        ] {
            let mut engine = Engine::new(EngineConfig::default());
            engine.apply(timed(0, add(2)));
            if has_notice {
                notice(&mut engine, 2, cut - 1);
            }
            engine.apply(timed(cut, remove(2)));
            if let Some(order) = mark_order {
                mark(&mut engine, 2, cut, order);
            }
            assert_eq!(
                engine.stats().power_offs,
                0,
                "count only after the decision"
            );
            engine.advance_to(LogTime(cut + 5_001));
            assert_counts(&mut engine, expected_power, expected_r4);
        }
    }

    #[test]
    fn marks_keep_the_clock_state_sources_and_watermark_until_the_inclusive_deadline() {
        for exclude_power_off in [false, true] {
            for order in [CUT, CUT + 15, DEADLINE, DEADLINE + 1] {
                let mut cfg = EngineConfig::default();
                cfg.rules.r4.exclude_power_off = exclude_power_off;
                let mut engine = Engine::new(cfg);
                engine.apply(timed(0, add(2)));
                engine.apply(timed(CUT, remove(2)));
                let snapshot = engine.snapshot();
                let stats = engine.stats().clone();
                let summaries = engine.open_summaries();
                let watermark = engine.driver_needed_through();
                for _ in 0..2 {
                    mark(&mut engine, 2, CUT, order);
                    assert_eq!(engine.now(), Some(LogTime(CUT)));
                    assert_eq!(engine.snapshot(), snapshot);
                    assert_eq!(engine.stats(), &stats);
                    assert_eq!(engine.open_summaries(), summaries);
                    assert_eq!(engine.driver_needed_through(), watermark);
                    assert!(detections(&mut engine).is_empty());
                }
                assert_eq!(
                    watermark,
                    Some(if exclude_power_off {
                        LogTime(DEADLINE)
                    } else {
                        DAY_END
                    })
                );
                engine.advance_to(LogTime(DEADLINE));
                assert_eq!(engine.stats().power_offs, 0);
                assert!(detections(&mut engine).is_empty());
                engine.advance_to(LogTime(DEADLINE + 1));
                let accepted = order <= DEADLINE;
                assert_counts(&mut engine, u64::from(accepted), u64::from(!accepted));
            }
        }
    }

    #[test]
    fn unmatched_markers_are_discarded_without_reserving_a_future_cut() {
        let mut baseline = Engine::new(EngineConfig::default());
        let mut marked = Engine::new(EngineConfig::default());
        for engine in [&mut baseline, &mut marked] {
            engine.apply(timed(0, add(2)));
        }
        mark(&mut marked, 2, CUT, CUT);
        assert_eq!(marked.now(), Some(LogTime(0)));
        for engine in [&mut baseline, &mut marked] {
            engine.apply(timed(CUT, remove(2)));
        }
        for (key, content) in [(3, CUT), (2, CUT - 1), (2, CUT + 1)] {
            mark(&mut marked, key, content, CUT + 15);
        }
        assert_eq!(marked.snapshot(), baseline.snapshot());
        assert_eq!(marked.stats(), baseline.stats());
        assert_eq!(marked.open_summaries(), baseline.open_summaries());
        assert_eq!(
            marked.driver_needed_through(),
            baseline.driver_needed_through()
        );
        for engine in [&mut baseline, &mut marked] {
            engine.advance_to(LogTime(DEADLINE + 1));
        }
        assert_eq!(marked.snapshot(), baseline.snapshot());
        assert_eq!(marked.stats(), baseline.stats());
        assert_eq!(marked.open_summaries(), baseline.open_summaries());
        assert_eq!(detections(&mut marked), detections(&mut baseline));
    }

    #[test]
    fn a_reused_slot_and_a_shared_end_start_timestamp_keep_the_old_identity() {
        // Both serials are synthetic labels, unrelated to any real tracker.
        for reconnect_delay in [0, 3_000] {
            let mut engine = Engine::new(EngineConfig::default());
            let serial = |name: &str| Event::SerialKnown {
                tracker: TrackerKey(2),
                serial: Serial(name.to_owned()),
                hub_number: None,
                firmware: None,
            };
            engine.apply(timed(0, add(2)));
            engine.apply(timed(0, serial("FAKE_USER_OFF_A")));
            engine.apply(timed(CUT, remove(2)));
            let reconnected = CUT + reconnect_delay;
            engine.apply(timed(reconnected, add(2)));
            engine.apply(timed(reconnected, serial("FAKE_USER_OFF_B")));
            mark(&mut engine, 2, CUT, reconnected + 1);
            let second_cut = reconnected + 40_000;
            engine.apply(timed(second_cut, remove(2)));
            mark(&mut engine, 2, CUT, second_cut + 1);
            engine.advance_to(LogTime(second_cut + 5_001));
            let raised = assert_counts(&mut engine, 1, 1);
            assert_eq!(raised[0].serial.as_ref().unwrap().0, "FAKE_USER_OFF_B");
            let summary = &engine.open_summaries()[0];
            let row = |serial| {
                summary
                    .trackers
                    .iter()
                    .find(|row| row.serial.as_deref() == Some(serial))
                    .unwrap()
            };
            assert_eq!(row("FAKE_USER_OFF_A").power_offs, 1);
            assert_eq!(row("FAKE_USER_OFF_A").unexpected_disconnects, 0);
            assert_eq!(row("FAKE_USER_OFF_B").power_offs, 0);
            assert_eq!(row("FAKE_USER_OFF_B").unexpected_disconnects, 1);
        }
    }

    #[test]
    fn marked_cuts_remain_in_the_existing_burst_exclusion_for_other_trackers() {
        for (delay, expected_r4) in [(1_000, 0), (10_000, 1)] {
            let mut engine = Engine::new(EngineConfig::default());
            engine.apply(timed(0, add(2)));
            engine.apply(timed(0, add(3)));
            engine.apply(timed(CUT, remove(2)));
            mark(&mut engine, 2, CUT, CUT + 1);
            engine.apply(timed(CUT + delay, remove(3)));
            engine.advance_to(LogTime(CUT + delay + 5_001));
            let raised = assert_counts(&mut engine, 1, expected_r4);
            if expected_r4 != 0 {
                assert_eq!(raised[0].tracker, Some(TrackerKey(3)));
            }
        }
    }

    #[test]
    fn filtered_cuts_still_count_markers_without_extending_the_driver_watermark() {
        #[derive(Clone, Copy)]
        enum Exclusion {
            Short,
            TrackerCommand,
            GlobalCommand,
            CommandAfterCut,
            ServerStarted,
            ServerStopped,
            DongleRemoved,
        }
        for exclude_power_off in [false, true] {
            for exclusion in [
                Exclusion::Short,
                Exclusion::TrackerCommand,
                Exclusion::GlobalCommand,
                Exclusion::CommandAfterCut,
                Exclusion::ServerStarted,
                Exclusion::ServerStopped,
                Exclusion::DongleRemoved,
            ] {
                for marked in [false, true] {
                    let mut cfg = EngineConfig::default();
                    cfg.rules.r4.exclude_power_off = exclude_power_off;
                    let mut engine = Engine::new(cfg);
                    let connected = if matches!(exclusion, Exclusion::Short) {
                        CUT - 10_000
                    } else {
                        0
                    };
                    engine.apply(timed(connected, add(2)));
                    if matches!(
                        exclusion,
                        Exclusion::TrackerCommand | Exclusion::GlobalCommand
                    ) {
                        engine.apply(timed(
                            CUT - 1,
                            Event::PcCommand {
                                tracker: matches!(exclusion, Exclusion::TrackerCommand)
                                    .then_some(TrackerKey(2)),
                                kind: "PowerOff".to_owned(),
                            },
                        ));
                    }
                    engine.apply(timed(CUT, remove(2)));
                    let before_post = matches!(
                        exclusion,
                        Exclusion::CommandAfterCut
                            | Exclusion::ServerStarted
                            | Exclusion::ServerStopped
                            | Exclusion::DongleRemoved
                    );
                    assert_eq!(
                        engine.driver_needed_through(),
                        Some(if before_post && exclude_power_off {
                            LogTime(DEADLINE)
                        } else {
                            DAY_END
                        })
                    );
                    let post = match exclusion {
                        // Existing command behavior only cancels a cut at the same timestamp.
                        Exclusion::CommandAfterCut => Some((
                            CUT,
                            Event::PcCommand {
                                tracker: Some(TrackerKey(2)),
                                kind: "PowerOff".to_owned(),
                            },
                        )),
                        Exclusion::ServerStarted => Some((CUT + 1, Event::ServerStarted)),
                        Exclusion::ServerStopped => Some((CUT + 1, Event::ServerStopped)),
                        Exclusion::DongleRemoved => Some((CUT + 1, Event::DongleRemoved)),
                        _ => None,
                    };
                    if let Some((at, event)) = post {
                        engine.apply(timed(at, event));
                    }
                    assert_eq!(engine.driver_needed_through(), Some(DAY_END));
                    if marked {
                        mark(&mut engine, 2, CUT, CUT + 2);
                    }
                    assert_eq!(engine.driver_needed_through(), Some(DAY_END));
                    engine.advance_to(LogTime(DEADLINE + 1));
                    assert_counts(&mut engine, u64::from(marked), 0);
                }
            }
        }
    }

    #[test]
    fn three_burst_disconnects_with_marks_each_count_once() {
        let mut engine = Engine::new(EngineConfig::default());
        for key in 1..=3 {
            engine.apply(timed(0, add(key)));
        }
        for key in 1..=3 {
            let cut = CUT + i64::from(key - 1) * 100;
            engine.apply(timed(cut, remove(key)));
            mark(&mut engine, key, cut, cut + 1);
            mark(&mut engine, key, cut, cut + 2);
        }
        assert_eq!(engine.driver_needed_through(), Some(DAY_END));
        engine.advance_to(LogTime(CUT + 5_201));
        assert_counts(&mut engine, 3, 0);
        assert_eq!(engine.open_summaries()[0].trackers.len(), 3);
        assert!(
            engine.open_summaries()[0]
                .trackers
                .iter()
                .all(|row| row.power_offs == 1)
        );
    }

    #[cfg(feature = "serde")]
    #[test]
    fn the_existing_summary_json_shape_is_unchanged_by_a_mark() {
        let mut engine = Engine::new(EngineConfig::default());
        engine.apply(timed(0, add(2)));
        engine.apply(timed(CUT, remove(2)));
        let before = serde_json::to_value(&engine.open_summaries()[0]).unwrap();
        mark(&mut engine, 2, CUT, CUT + 15);
        engine.advance_to(LogTime(DEADLINE + 1));
        let after = serde_json::to_value(&engine.open_summaries()[0]).unwrap();
        let keys = |value: &serde_json::Value| {
            value
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect::<Vec<_>>()
        };
        assert_eq!(keys(&before), keys(&after));
        assert_eq!(keys(&before["trackers"][0]), keys(&after["trackers"][0]));
        assert_eq!(after["trackers"][0]["power_offs"], 1);
        assert_eq!(after["trackers"][0]["unexpected_disconnects"], 0);
        assert_eq!(before["schema"], after["schema"]);
    }
}
