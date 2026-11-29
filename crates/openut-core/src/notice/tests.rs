use crate::state::State;

use super::*;
use Channel::{Desktop, Vr};
use RuleId::{B1, R1, R2, R3, R4, R5};
use Step::{Ended, Escalated, Raised, Resolved};

fn scheduler(min_gap_s: u64) -> NoticeScheduler {
    NoticeScheduler::new(NoticeConfig {
        min_gap_s,
        ..NoticeConfig::default()
    })
}

fn snapshot(at: i64) -> Snapshot {
    State::default().snapshot(LogTime(at))
}

fn apply(scheduler: &mut NoticeScheduler, rule: RuleId, episode: u64, step: Step, at: i64) {
    apply_to(scheduler, rule, episode, step, at, (Some(1), None));
}

fn apply_to(
    scheduler: &mut NoticeScheduler,
    rule: RuleId,
    episode: u64,
    step: Step,
    at: i64,
    (tracker, serial): (Option<u16>, Option<&str>),
) {
    scheduler.advance_to(LogTime(at));
    scheduler.apply(
        &Detection {
            rule,
            tracker: tracker.map(TrackerKey),
            episode,
            serial: serial.map(|serial| Serial(serial.to_owned())),
            conn: Some(ConnId(episode)),
            host_wifi_queried: None,
            step,
            at: LogTime(at),
        },
        &snapshot(at),
    );
}

fn take_pushes(scheduler: &mut NoticeScheduler) -> Vec<Notice> {
    scheduler
        .drain()
        .into_iter()
        .filter(|notice| notice.push)
        .collect()
}

#[test]
fn delivery_table_and_reconnected_display_lifetime() {
    for rule in [R1, R2, R3, R4, R5] {
        for terminal in [Resolved, Ended] {
            let mut scheduler = scheduler(0);
            apply(&mut scheduler, rule, 1, Raised, 0);
            let mut delivered = scheduler.drain();
            if rule == R1 {
                apply(&mut scheduler, rule, 1, Escalated, 180_000);
                delivered.extend(scheduler.drain());
            }
            apply(&mut scheduler, rule, 1, terminal, 181_000);
            delivered.extend(scheduler.drain());
            assert_eq!(
                delivered
                    .into_iter()
                    .map(|notice| (notice.step, notice.push))
                    .collect::<Vec<_>>(),
                if rule == R1 {
                    vec![
                        (Raised, true),
                        (Escalated, true),
                        (terminal, terminal == Resolved),
                    ]
                } else {
                    vec![(Raised, true), (terminal, false)]
                }
            );
            if rule == R4 && terminal == Resolved {
                assert_eq!(scheduler.live()[0].step, Resolved);
                assert_eq!(scheduler.next_deadline(), Some(LogTime(211_000)));
                scheduler.advance_to(LogTime(210_999));
                assert_eq!(scheduler.live().len(), 1);
                scheduler.advance_to(LogTime(211_000));
            }
            assert!(scheduler.live().is_empty());
        }
    }
}

#[test]
fn cooldown_starts_after_r2_r3_r5_end_and_elapsed_boundary_is_allowed() {
    for rule in [R2, R3, R5] {
        for elapsed in [299_999, 300_000] {
            let mut scheduler = scheduler(0);
            apply(&mut scheduler, rule, 1, Raised, 0);
            assert_eq!(take_pushes(&mut scheduler).len(), 1);
            apply(&mut scheduler, rule, 1, Ended, 100);
            apply(&mut scheduler, rule, 2, Raised, 100 + elapsed);
            let pushes = take_pushes(&mut scheduler);
            assert_eq!(pushes.len(), usize::from(elapsed == 300_000));
            assert_eq!(scheduler.live()[0].episode, 2);
        }
    }

    let mut scheduler = scheduler(10);
    for (episode, at) in [(1, 0), (2, 180_000), (3, 360_000)] {
        apply(&mut scheduler, R1, episode, Raised, at);
        assert_eq!(take_pushes(&mut scheduler).len(), 1);
        apply(&mut scheduler, R1, episode, Ended, at + 1);
    }
    assert!(take_pushes(&mut scheduler).is_empty());
}

#[test]
fn r4_repetitions_match_serial_if_both_are_known_and_slot_otherwise() {
    for (first, next, expected_push) in [
        ((Some(2), Some("S")), (Some(4), Some("S")), false),
        ((Some(2), Some("S")), (Some(2), Some("T")), true),
        ((Some(2), Some("S")), (Some(2), None), false),
        ((Some(2), None), (Some(2), None), false),
        ((Some(2), None), (Some(4), None), true),
    ] {
        let mut scheduler = scheduler(10);
        apply_to(&mut scheduler, R4, 1, Raised, 0, first);
        assert_eq!(take_pushes(&mut scheduler).len(), 1);
        apply_to(&mut scheduler, R4, 1, Resolved, 20_000, first);
        apply_to(&mut scheduler, R4, 2, Raised, 180_000, next);
        assert_eq!(!take_pushes(&mut scheduler).is_empty(), expected_push);
        assert_eq!(
            scheduler.live()[0].repetitions,
            if expected_push { 1 } else { 2 }
        );
    }
}

#[test]
fn gap_batches_waiting_notices_and_leaves_live_items_ungrouped() {
    let mut scheduler = scheduler(10);
    apply(&mut scheduler, R1, 1, Raised, 0);
    assert_eq!(take_pushes(&mut scheduler).len(), 1);
    apply(&mut scheduler, R2, 2, Raised, 2_000);
    apply(&mut scheduler, R5, 3, Raised, 3_000);
    apply(&mut scheduler, R4, 4, Raised, 9_999);
    scheduler.advance_to(LogTime(10_000));
    assert!(take_pushes(&mut scheduler).is_empty());
    assert_eq!(scheduler.next_deadline(), Some(LogTime(10_000)));
    scheduler.advance_to(LogTime(10_001));
    let [notice] = take_pushes(&mut scheduler)
        .try_into()
        .expect("one bundled push");
    assert_eq!((notice.rule, notice.at), (R4, LogTime(10_000)));
    assert_eq!(notice.other_count, 2);
    assert!(
        scheduler
            .live()
            .iter()
            .all(|notice| notice.other_count == 0)
    );
}

#[test]
fn waiting_notices_disappear_if_fixed_at_the_deadline_or_ended_before_it() {
    let mut scheduler = scheduler(10);
    apply(&mut scheduler, R1, 1, Raised, 0);
    assert_eq!(take_pushes(&mut scheduler).len(), 1);
    apply(&mut scheduler, R2, 2, Raised, 3_000);
    apply(&mut scheduler, R3, 3, Raised, 4_000);
    apply(&mut scheduler, R3, 3, Ended, 9_999);
    apply(&mut scheduler, R2, 2, Resolved, 10_000);
    scheduler.advance_to(LogTime(10_001));
    assert!(take_pushes(&mut scheduler).is_empty());
    assert_eq!(scheduler.live().len(), 1);
}

#[test]
fn a_disconnect_prepared_at_52_seconds_is_withdrawn_before_drain() {
    for terminal in [Ended, Resolved] {
        let mut scheduler = scheduler(10);
        apply(&mut scheduler, R1, 1, Raised, 42_000);
        assert_eq!(take_pushes(&mut scheduler)[0].rule, R1);
        apply(&mut scheduler, R4, 2, Raised, 45_000);
        scheduler.advance_to(LogTime(52_001));
        assert_eq!(scheduler.last_push(Desktop), Some(LogTime(52_000)));

        apply(&mut scheduler, R4, 2, terminal, 52_001);
        let notices = scheduler.drain();
        assert!(notices.iter().all(|notice| !notice.push));
        assert!(notices.iter().any(|notice| notice.step == terminal));
        assert_eq!(scheduler.last_push(Desktop), Some(LogTime(42_000)));

        // The withdrawn disconnect starts neither the cadence nor the R4 cooldown.
        apply(&mut scheduler, R4, 3, Raised, 53_000);
        let [fresh] = take_pushes(&mut scheduler).try_into().expect("new R4 push");
        assert_eq!(
            (fresh.episode, fresh.at, fresh.repetitions),
            (3, LogTime(53_000), 1)
        );
    }
}

#[test]
fn an_overlapping_unknown_disconnect_uses_only_a_delivered_cooldown() {
    for (restore_known, drain_at) in [(true, 55_000), (false, 55_000), (false, 62_001)] {
        let mut scheduler = scheduler(10);
        apply(&mut scheduler, R1, 1, Raised, 42_000);
        assert_eq!(take_pushes(&mut scheduler).len(), 1);
        apply_to(
            &mut scheduler,
            R4,
            2,
            Raised,
            45_000,
            (Some(1), Some("KNOWN")),
        );
        apply_to(&mut scheduler, R4, 3, Raised, 54_000, (Some(1), None));
        if restore_known {
            apply_to(
                &mut scheduler,
                R4,
                2,
                Resolved,
                55_000,
                (Some(1), Some("KNOWN")),
            );
        }
        scheduler.advance_to(LogTime(drain_at));

        let output = scheduler.drain();
        let pushes: Vec<_> = output.iter().filter(|notice| notice.push).collect();
        assert_eq!(pushes.len(), 1);
        let second = scheduler
            .live()
            .into_iter()
            .find(|notice| notice.episode == 3)
            .unwrap();
        if restore_known {
            assert_eq!((pushes[0].episode, pushes[0].at), (3, LogTime(54_000)));
            assert_eq!(second.repetitions, 1);
        } else {
            assert_eq!((pushes[0].episode, pushes[0].at), (2, LogTime(52_000)));
            assert_eq!(second.repetitions, 2);
            assert!(
                output
                    .iter()
                    .any(|notice| notice.episode == 3 && !notice.push && notice.repetitions == 2)
            );
        }
        scheduler.advance_to(LogTime(80_000));
        assert!(take_pushes(&mut scheduler).is_empty());
    }
}

#[test]
fn an_already_prepared_batch_promotes_its_next_live_candidate() {
    let mut scheduler = scheduler(10);
    apply(&mut scheduler, R1, 1, Raised, 42_000);
    assert_eq!(take_pushes(&mut scheduler).len(), 1);
    apply(&mut scheduler, R4, 2, Raised, 45_000);
    apply(&mut scheduler, R2, 3, Raised, 46_000);
    apply(&mut scheduler, R3, 4, Raised, 47_000);
    apply(&mut scheduler, R5, 5, Raised, 48_000);
    scheduler.advance_to(LogTime(52_001));
    apply(&mut scheduler, R2, 3, Resolved, 52_001);
    apply(&mut scheduler, R4, 2, Ended, 52_001);

    let [winner] = take_pushes(&mut scheduler)
        .try_into()
        .expect("remaining batch");
    assert_eq!(
        (winner.rule, winner.episode, winner.at),
        (R3, 4, LogTime(52_000))
    );
    assert_eq!(winner.other_count, 1);
    assert_eq!(
        scheduler
            .live()
            .iter()
            .map(|notice| notice.rule)
            .collect::<Vec<_>>(),
        [R1, R3, R5]
    );
}

#[test]
fn cancelling_an_r2_push_preserves_end_based_cooldown() {
    let mut scheduler = scheduler(10);
    apply(&mut scheduler, R2, 1, Raised, 0);
    apply(&mut scheduler, R2, 1, Resolved, 100);
    assert!(take_pushes(&mut scheduler).is_empty());

    apply(&mut scheduler, R2, 2, Raised, 101);
    assert!(take_pushes(&mut scheduler).is_empty());
}

#[test]
fn catch_up_releases_only_live_notices_and_groups_by_priority() {
    for gap in [0, 10] {
        let mut scheduler = scheduler(gap);
        scheduler.set_catching_up(true, LogTime(0));
        apply(&mut scheduler, R1, 1, Raised, 100);
        apply(&mut scheduler, R1, 1, Resolved, 200);
        apply(&mut scheduler, R5, 2, Raised, 300);
        apply(&mut scheduler, R3, 3, Raised, 400);
        assert!(take_pushes(&mut scheduler).is_empty());
        scheduler.set_catching_up(false, LogTime(1_000));
        let notices = take_pushes(&mut scheduler);
        let rules: Vec<_> = notices.iter().map(|notice| notice.rule).collect();
        if gap == 0 {
            assert_eq!(rules, [R3, R5]);
        } else {
            assert_eq!(rules, [R3]);
        }
        assert_eq!(notices[0].at, LogTime(1_000));
        assert_eq!(notices[0].other_count, usize::from(gap != 0));
    }
}

#[test]
fn rebuild_matches_delivered_stage_by_rule_and_subject_not_episode_or_connection() {
    for was_escalated in [false, true] {
        let mut scheduler = scheduler(0);
        apply_to(&mut scheduler, R1, 1, Raised, 0, (Some(1), Some("S")));
        if was_escalated {
            apply_to(&mut scheduler, R1, 1, Escalated, 10, (Some(1), Some("S")));
        }
        assert_eq!(
            take_pushes(&mut scheduler).len(),
            if was_escalated { 2 } else { 1 }
        );
        scheduler.rebuild();
        scheduler.set_catching_up(true, LogTime(0));
        apply_to(&mut scheduler, R1, 2, Raised, 20, (Some(4), Some("S")));
        scheduler.set_catching_up(false, LogTime(20));
        assert!(take_pushes(&mut scheduler).is_empty());
        apply_to(&mut scheduler, R1, 2, Escalated, 30, (Some(4), Some("S")));
        assert_eq!(
            take_pushes(&mut scheduler).len(),
            if was_escalated { 0 } else { 1 }
        );

        scheduler.rebuild();
        scheduler.set_catching_up(true, LogTime(0));
        apply_to(&mut scheduler, R1, 2, Raised, 40, (Some(4), Some("T")));
        scheduler.set_catching_up(false, LogTime(40));
        assert_eq!(
            take_pushes(&mut scheduler)[0].serial,
            Some(Serial("T".into()))
        );
        assert_eq!(scheduler.live().len(), 1);
    }
}

#[test]
fn stopping_rolls_back_undrained_pushes_and_cancels_the_waiting_batch() {
    let mut scheduler = scheduler(10);
    apply(&mut scheduler, R4, 1, Raised, 0);
    apply(&mut scheduler, R2, 2, Raised, 1_000);
    scheduler.set_hub_down(true);
    assert_eq!(scheduler.next_deadline(), None);
    let notices = scheduler.drain();
    assert_eq!(notices.len(), 2);
    assert!(notices.iter().all(|notice| !notice.push));
    apply(&mut scheduler, R4, 1, Ended, 2_000);
    apply(&mut scheduler, R2, 2, Ended, 2_000);
    scheduler.set_hub_down(false);
    apply(&mut scheduler, R4, 3, Raised, 3_000);
    let pushes = take_pushes(&mut scheduler);
    assert_eq!((pushes[0].rule, pushes[0].at), (R4, LogTime(3_000)));
    apply(&mut scheduler, R2, 4, Raised, 13_000);
    assert_eq!(take_pushes(&mut scheduler)[0].rule, R2);
}

#[test]
fn stopping_preserves_delivered_cooldown_but_never_replays_muted_notices() {
    let mut scheduler = scheduler(10);
    apply(&mut scheduler, R4, 1, Raised, 0);
    assert_eq!(take_pushes(&mut scheduler).len(), 1);
    scheduler.set_hub_down(true);
    scheduler.set_catching_up(true, LogTime(1_000));
    apply(&mut scheduler, R2, 2, Raised, 1_000);
    apply(&mut scheduler, R4, 1, Resolved, 2_000);
    apply(&mut scheduler, R5, 3, Raised, 4_000);
    scheduler.set_catching_up(false, LogTime(10_000));
    scheduler.set_hub_down(false);
    assert!(take_pushes(&mut scheduler).is_empty());
    assert_eq!(scheduler.live().len(), 3);
    apply(&mut scheduler, R2, 2, Ended, 30_000);
    apply(&mut scheduler, R2, 4, Raised, 31_000);
    apply(&mut scheduler, R4, 5, Raised, 50_000);
    let pushes = take_pushes(&mut scheduler);
    assert_eq!(pushes.len(), 1);
    assert_eq!((pushes[0].rule, pushes[0].episode), (R2, 4));
}

#[test]
fn a_hub_restart_during_catch_up_only_releases_new_active_notices() {
    let mut scheduler = scheduler(0);
    scheduler.set_hub_down(true);
    scheduler.set_catching_up(true, LogTime(0));
    apply(&mut scheduler, R4, 1, Raised, 1_000);
    scheduler.set_hub_down(false);
    apply(&mut scheduler, R2, 2, Raised, 50_000);
    scheduler.set_catching_up(false, LogTime(50_000));

    let [notice] = take_pushes(&mut scheduler)
        .try_into()
        .expect("one fresh push");
    assert_eq!(notice.rule, R2);
    assert_eq!(scheduler.live().len(), 2);
}

#[test]
fn destinations_match_the_rule_table() {
    for rule in [R1, R2, R3] {
        assert_eq!(route(rule, true), Desktop);
        assert_eq!(route(rule, false), Desktop);
    }
    for rule in [R4, R5, B1] {
        assert_eq!(route(rule, true), Vr);
        assert_eq!(route(rule, false), Desktop);
    }
    let mut scheduler = scheduler(0);
    scheduler.set_steamvr_running(true, LogTime(0));
    for (step, at) in [(Raised, 0), (Escalated, 180_000), (Resolved, 181_000)] {
        apply(&mut scheduler, R1, 1, step, at);
        let [notice] = take_pushes(&mut scheduler).try_into().expect("one R1 push");
        assert_eq!((notice.step, notice.channel), (step, Desktop));
    }
}

fn push_keys(notices: Vec<Notice>) -> Vec<(Channel, LogTime, RuleId, TrackerKey, usize)> {
    notices
        .into_iter()
        .filter(|notice| notice.push)
        .map(|notice| {
            (
                notice.channel,
                notice.at,
                notice.rule,
                notice.tracker.unwrap(),
                notice.other_count,
            )
        })
        .collect()
}

#[test]
fn each_destination_tracks_its_own_gap_and_groups_only_its_waiting_notices() {
    for battery_warning in [false, true] {
        let mut scheduler = scheduler(10);
        scheduler.set_steamvr_running(true, LogTime(0));
        apply_to(&mut scheduler, R4, 1, Raised, 0, (Some(1), None));
        let mut out = scheduler.drain();
        apply_to(&mut scheduler, R1, 2, Raised, 3_000, (Some(3), None));
        apply_to(&mut scheduler, R4, 3, Raised, 3_000, (Some(2), None));
        out.extend(scheduler.drain());
        if battery_warning {
            scheduler.advance_to(LogTime(5_000));
            scheduler.battery_low(
                &Detection {
                    rule: B1,
                    tracker: Some(TrackerKey(3)),
                    episode: 4,
                    serial: None,
                    conn: Some(ConnId(4)),
                    host_wifi_queried: None,
                    step: Raised,
                    at: LogTime(5_000),
                },
                &snapshot(5_000),
                19,
            );
        }
        scheduler.advance_to(LogTime(10_001));
        let mut delivered_batteries = Vec::new();
        out.extend(scheduler.drain_with(|episode| delivered_batteries.push(episode)));
        assert_eq!(
            delivered_batteries,
            if battery_warning { vec![4] } else { Vec::new() }
        );
        assert_eq!(
            push_keys(out),
            [
                (Vr, LogTime(0), R4, TrackerKey(1), 0),
                (Desktop, LogTime(3_000), R1, TrackerKey(3), 0),
                (
                    Vr,
                    LogTime(10_000),
                    R4,
                    TrackerKey(2),
                    usize::from(battery_warning)
                ),
            ]
        );
    }
}

#[test]
fn fallback_combines_vr_and_desktop_notices_without_changing_live_state() {
    let mut views = Vec::new();
    for steamvr in [false, true] {
        let mut scheduler = scheduler(10);
        scheduler.set_steamvr_running(steamvr, LogTime(0));
        let mut out = Vec::new();
        for (rule, episode, time, key) in [(R4, 1, 0, 1), (R3, 2, 3_000, 3), (R4, 3, 6_000, 2)] {
            apply_to(
                &mut scheduler,
                rule,
                episode,
                Raised,
                time,
                (Some(key), None),
            );
            out.extend(scheduler.drain());
        }
        scheduler.advance_to(LogTime(10_001));
        out.extend(scheduler.drain());
        let mut expected = vec![(route(R4, steamvr), LogTime(0), R4, TrackerKey(1), 0)];
        if steamvr {
            expected.push((Desktop, LogTime(3_000), R3, TrackerKey(3), 0));
        }
        expected.push((
            route(R4, steamvr),
            LogTime(10_000),
            R4,
            TrackerKey(2),
            usize::from(!steamvr),
        ));
        assert_eq!(push_keys(out), expected);
        views.push(scheduler.live());
    }
    assert_eq!(views[0], views[1]);
}

#[test]
fn waiting_disconnect_is_discarded_when_resolved_or_hub_stops() {
    for hub_stops in [false, true] {
        for steamvr in [false, true] {
            let mut scheduler = scheduler(10);
            scheduler.set_steamvr_running(steamvr, LogTime(0));
            apply_to(&mut scheduler, R3, 1, Raised, 0, (Some(3), None));
            let mut out = scheduler.drain();
            apply_to(&mut scheduler, R4, 2, Raised, 3_000, (Some(2), None));
            out.extend(scheduler.drain());
            if hub_stops {
                scheduler.advance_to(LogTime(6_000));
                scheduler.set_hub_down(true);
            } else {
                apply_to(&mut scheduler, R4, 2, Resolved, 6_000, (Some(2), None));
            }
            scheduler.advance_to(LogTime(10_001));
            out.extend(scheduler.drain());
            let mut expected = vec![(Desktop, LogTime(0), R3, TrackerKey(3), 0)];
            if steamvr {
                expected.push((Vr, LogTime(3_000), R4, TrackerKey(2), 0));
            }
            assert_eq!(push_keys(out), expected);
        }
    }
}

#[test]
fn r4_cooldown_uses_the_delivery_time_after_waiting_for_its_channel() {
    for steamvr in [false, true] {
        let mut scheduler = scheduler(10);
        scheduler.set_steamvr_running(steamvr, LogTime(0));
        apply_to(&mut scheduler, R3, 1, Raised, 0, (Some(3), None));
        let mut out = scheduler.drain();
        apply_to(
            &mut scheduler,
            R4,
            2,
            Raised,
            3_000,
            (Some(1), Some("TEST-A")),
        );
        out.extend(scheduler.drain());
        // Drain before the recovery so the waiting message has left the engine.
        scheduler.advance_to(LogTime(10_001));
        out.extend(scheduler.drain());
        apply_to(
            &mut scheduler,
            R4,
            2,
            Resolved,
            20_000,
            (Some(1), Some("TEST-A")),
        );
        out.extend(scheduler.drain());
        apply_to(
            &mut scheduler,
            R4,
            3,
            Raised,
            305_000,
            (Some(1), Some("TEST-A")),
        );
        out.extend(scheduler.drain());
        let mut expected = vec![(Desktop, LogTime(0), R3, TrackerKey(3), 0)];
        if steamvr {
            expected.extend([
                (Vr, LogTime(3_000), R4, TrackerKey(1), 0),
                (Vr, LogTime(305_000), R4, TrackerKey(1), 0),
            ]);
        } else {
            expected.push((Desktop, LogTime(10_000), R4, TrackerKey(1), 0));
            assert_eq!(
                scheduler
                    .live()
                    .into_iter()
                    .find(|notice| notice.episode == 3)
                    .unwrap()
                    .repetitions,
                2
            );
        }
        assert_eq!(push_keys(out), expected);
    }
}

#[test]
fn rerouting_applies_the_new_destination_gap_to_waiting_and_staged_notices() {
    for at in [6_000, 10_001] {
        let mut scheduler = scheduler(10);
        scheduler.set_steamvr_running(true, LogTime(0));
        apply_to(&mut scheduler, R4, 1, Raised, 0, (Some(1), None));
        assert_eq!(take_pushes(&mut scheduler)[0].channel, Vr);
        apply_to(&mut scheduler, R1, 2, Raised, 3_000, (Some(3), None));
        assert_eq!(take_pushes(&mut scheduler)[0].channel, Desktop);
        apply_to(&mut scheduler, R4, 3, Raised, 4_000, (Some(2), None));
        scheduler.advance_to(LogTime(at));
        scheduler.set_steamvr_running(false, LogTime(at));
        assert_eq!(scheduler.next_deadline(), Some(LogTime(13_000)));
        scheduler.advance_to(LogTime(13_000));
        assert!(take_pushes(&mut scheduler).is_empty());
        scheduler.advance_to(LogTime(13_001));
        assert_eq!(
            push_keys(scheduler.drain()),
            [(Desktop, LogTime(13_000), R4, TrackerKey(2), 0)]
        );
    }
}

#[test]
fn replayed_routing_scenarios_change_delivery_counts_without_changing_detections() {
    use crate::engine::{Engine, EngineConfig, Output};
    use crate::event::{Event, Timed};
    use crate::time::UtcOffset;

    let add = |key| Event::TrackerAdded {
        tracker: TrackerKey(key),
        usb: false,
    };
    let remove = |key| Event::TrackerRemoved {
        tracker: TrackerKey(key),
        usb: false,
    };
    let host = Event::HostAssigned {
        tracker: TrackerKey(3),
    };
    let examples = [
        // A disconnect at 0 s, slow tracking at 3 s, and B disconnect at 6 s.
        (
            vec![
                (59_000, Some(remove(1))),
                (60_001, None),
                (62_000, Some(host.clone())),
                (63_001, None),
                (65_000, Some(remove(2))),
                (66_001, None),
                (70_001, None),
            ],
            [2, 3],
        ),
        // Slow tracking at 0 s and B disconnect at 3 s, resolved after 3 s.
        (
            vec![
                (59_000, Some(host.clone())),
                (60_001, None),
                (62_000, Some(remove(2))),
                (63_001, None),
                (66_000, Some(add(2))),
                (70_001, None),
            ],
            [1, 2],
        ),
        (
            vec![
                (59_000, Some(host.clone())),
                (60_001, None),
                (62_000, Some(remove(2))),
                (63_001, None),
                (66_000, Some(Event::ServerStopped)),
                (70_001, None),
            ],
            [1, 2],
        ),
        // A disconnects again at 305 s, after the VR cooldown only.
        (
            vec![
                (59_000, Some(host)),
                (60_001, None),
                (62_000, Some(remove(1))),
                (63_001, None),
                (70_001, None),
                (80_000, Some(add(1))),
                (364_000, Some(remove(1))),
                (365_001, None),
            ],
            [2, 3],
        ),
    ];
    for (events, counts) in examples {
        let mut outcomes = Vec::new();
        for (running, count) in [false, true].into_iter().zip(counts) {
            let mut config = EngineConfig::default();
            config.rules.r3.wait_s = 1;
            config.rules.r4.min_connected_s = 0;
            config.rules.r4.burst_s = 0;
            config.rules.r4.server_s = 0;
            config.rules.r4.notice_after_s = 1;
            let mut engine = Engine::new(config);
            engine.set_steamvr_running(running);
            for key in [1, 2, 3] {
                engine.apply(Timed {
                    at: LogTime(20_000),
                    offset: UtcOffset(0),
                    event: add(key),
                });
            }
            let mut detections = Vec::new();
            let mut pushes = 0;
            for (at, event) in events.iter().cloned() {
                if let Some(event) = event {
                    let stopped = event == Event::ServerStopped;
                    engine.apply(Timed {
                        at: LogTime(at),
                        offset: UtcOffset(0),
                        event,
                    });
                    if stopped {
                        engine.set_hub_down(true);
                    }
                } else {
                    engine.advance_to(LogTime(at));
                }
                for output in engine.drain() {
                    match output {
                        Output::Detection(detection) => detections.push(detection),
                        Output::Notice(notice) => pushes += u64::from(notice.push),
                        Output::DayClosed(_) => panic!("short replay cannot close a day"),
                    }
                }
            }
            assert_eq!(pushes, count);
            let mut stats = engine.stats().clone();
            let mut summaries = engine.open_summaries();
            assert_eq!(stats.pushes, pushes);
            assert_eq!(summaries[0].pushes, pushes);
            stats.pushes = 0;
            summaries[0].pushes = 0;
            outcomes.push((detections, engine.snapshot(), stats, summaries));
        }
        assert_eq!(outcomes[0], outcomes[1]);
    }
}
