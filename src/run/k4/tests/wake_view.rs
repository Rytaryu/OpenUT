//! Waiting guidance observes both feature replies and unsolicited status reports.

use super::*;
use openut_runtime::wake::StartupWakeOutcome;

fn view(replay: &Replay) -> openut_runtime::RuntimeView {
    replay
        .tracking
        .connection_runtime_view()
        .with_wake(replay.transport.wake_view())
}

#[test]
fn reply_only_startup_updates_the_display_fact_without_more_commands() {
    let mut replay = Replay::new(
        openut_command::FeatureSet::all(),
        0,
        0,
        WakeConfig {
            watch_ms: 0,
            ..WakeConfig::default()
        },
    );
    assert_eq!(view(&replay).startup_wake, StartupWakeOutcome::Pending);
    assert_eq!(view(&replay).recorded_slots, None);
    replay.replies.lock().unwrap().push_back(Some(empty()));
    replay.tick(0);
    assert_eq!(view(&replay).startup_wake, StartupWakeOutcome::NotNeeded);
    assert_eq!(view(&replay).recorded_slots, Some(false));
    assert_eq!(replay.frames().len(), 1);
    replay.tick(30_000);
    assert_eq!(replay.frames().len(), 1);
}

#[test]
fn a_new_feature_reply_replaces_an_older_passive_record_fact() {
    let mut replay = Replay::new(
        openut_command::FeatureSet::all(),
        0,
        0,
        WakeConfig {
            watch_ms: 1,
            ..WakeConfig::default()
        },
    );
    replay.feed(statuses(0, empty()));
    assert_eq!(view(&replay).recorded_slots, Some(false));
    replay.replies.lock().unwrap().push_back(Some(p0()));
    replay.tick(1);
    assert_eq!(view(&replay).recorded_slots, Some(true));
    assert_eq!(view(&replay).startup_wake, StartupWakeOutcome::Woken);
    assert_eq!(replay.frames().len(), 2);
}

#[test]
fn k5_feature_replies_observe_records_even_without_any_wake_flow() {
    let mut replay = Replay::new(
        openut_command::FeatureSet::all(),
        0,
        0,
        WakeConfig::default(),
    );
    replay.transport.wake = None;
    replay.replies.lock().unwrap().push_back(Some(p0()));
    let outputs = replay
        .tracking
        .pairing_action(1, PairingAction::Open, Ok(()));
    replay.settle(1, outputs);
    assert_eq!(view(&replay).startup_wake, StartupWakeOutcome::Unavailable);
    assert_eq!(view(&replay).recorded_slots, Some(true));
    assert_eq!(replay.frames().len(), 2);
    replay.feed(statuses(2, empty()));
    assert_eq!(view(&replay).recorded_slots, Some(false));
    assert_eq!(replay.frames().len(), 2);
}

#[test]
fn a_late_worker_receipt_cannot_replace_a_newer_passive_status() {
    let mut replay = Replay::new(
        openut_command::FeatureSet::all(),
        0,
        0,
        WakeConfig::default(),
    );
    replay.transport.wake = None;
    let read = replay.block_next_query_read();
    let outputs = replay
        .tracking
        .pairing_action(100, PairingAction::Open, Ok(()));
    replay.step(100, outputs);
    read.wait_until_reading();
    let outputs = replay.tracking.report(&statuses(200, empty()));
    replay.step(200, outputs);
    assert_eq!(view(&replay).recorded_slots, Some(false));
    read.complete(150, Some(p0()));
    // The main thread must not overwrite the worker's read clock before it is captured.
    replay.settle_with_capture(200, Vec::new(), Some(200_000));
    assert_eq!(view(&replay).recorded_slots, Some(false));
    assert_eq!(view(&replay).startup_wake, StartupWakeOutcome::Unavailable);
    assert_eq!(replay.frames().len(), 2);
}
