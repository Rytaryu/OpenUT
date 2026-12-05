use super::*;

#[test]
fn post_wake_feature_reply_updates_the_snapshot_without_waking_again() {
    let mut replay = Replay::new(
        openut_command::FeatureSet::all(),
        0,
        0,
        WakeConfig {
            watch_ms: 0,
            ..WakeConfig::default()
        },
    );
    replay.replies.lock().unwrap().push_back(Some(p0()));
    replay.tick(0);
    assert_eq!(replay.frames().len(), 2);
    replay.feed(statuses(1, p0()));
    assert_eq!(replay.tracking.pairing_view().free, 2);
    assert!(replay.tracking.pairing_view().trackers.is_empty());
    let before = replay.tracking.current().slot_revisions;
    let mut refreshed = p0();
    refreshed[1] = empty()[1];
    replay.replies.lock().unwrap().push_back(Some(refreshed));
    replay.tick(999);
    assert_eq!(replay.frames().len(), 2);
    replay.tick(1_000);
    assert_eq!(replay.frames().len(), 3);
    assert_eq!(&replay.frames()[2][..2], &[0x1e, 1]);
    assert_eq!(replay.tracking.pairing_view().free, 3);
    assert!(replay.tracking.pairing_view().offline.is_empty());
    let after = replay.tracking.current().slot_revisions;
    assert_ne!(after[1], before[1]);
    assert_eq!(after[2], before[2]);
    replay.tick(60_000);
    assert_eq!(replay.frames().len(), 3);
    assert_eq!(replay.queries.load(Ordering::Relaxed), 2);
}

#[test]
fn dialog_connection_notice_refreshes_an_old_slot_without_expanding_admission() {
    let mut replay = Replay::new(
        openut_command::FeatureSet::all(),
        0,
        0,
        WakeConfig::default(),
    );
    replay.replies.lock().unwrap().push_back(Some(empty()));
    replay.tick(3_000);
    replay.replies.lock().unwrap().push_back(Some(empty()));
    let output = replay
        .tracking
        .pairing_action(3_100, PairingAction::Open, Ok(()));
    replay.settle(3_100, output);
    assert_eq!(replay.tracking.pairing_view().state, PairingState::Open);
    replay.feed(connection(3_200, 4));
    replay.feed(text(3_201, 4, b"NADSsynthetic-refresh-0004"));
    replay.feed(text(3_202, 4, b"NAZZ"));
    let mut old_slot = empty();
    old_slot[1] = SlotStatus {
        status: 8,
        timeout_ms: 0,
        flags: 0x32,
    };
    replay.replies.lock().unwrap().push_back(Some(old_slot));
    replay.tick(4_199);
    assert_eq!(replay.queries.load(Ordering::Relaxed), 2);
    replay.tick(4_200);
    assert_eq!(replay.queries.load(Ordering::Relaxed), 3);
    assert_eq!(replay.tracking.pairing_view().free, 3);
    assert!(replay.tracking.pairing_view().offline.is_empty());
    let before = replay.tracking.current().slot_revisions;
    assert_eq!(
        replay
            .tracking
            .pairing_view()
            .trackers
            .iter()
            .map(|row| row.slot.number())
            .collect::<Vec<_>>(),
        [4]
    );
    replay.replies.lock().unwrap().push_back(Some(empty()));
    assert_eq!(
        replay.transport.wake.as_ref().unwrap().next_deadline_ms(),
        Some(7_200)
    );
    replay.tick(7_200);
    assert_eq!(replay.queries.load(Ordering::Relaxed), 4);
    assert_eq!(replay.tracking.pairing_view().free, 4);
    let after = replay.tracking.current().slot_revisions;
    assert_ne!(after[1], before[1]);
    assert_eq!(after[4], before[4]);
    replay.tick(10_200);
    assert_eq!(replay.queries.load(Ordering::Relaxed), 4);
    let ids = replay
        .transport
        .take_logs()
        .iter()
        .map(|log| log.id)
        .filter(|id| {
            matches!(
                id,
                CommandId::Dc04w | CommandId::Dc04 | CommandId::Dc03a | CommandId::Dc03w
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        ids,
        [
            CommandId::Dc04w,
            CommandId::Dc04,
            CommandId::Dc03a,
            CommandId::Dc04w,
            CommandId::Dc04w
        ]
    );
}
