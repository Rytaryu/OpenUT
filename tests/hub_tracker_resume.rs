use openut_core::engine::EngineConfig;
use openut_hublog::replay::{ReplayFile, replay_with_flush};

// Synthetic timestamps and device indices reproduce the disconnect and recovery sequence.
#[test]
fn wireless_tracker_resume_restores_loss_summary() {
    let source = concat!(
        "\u{feff}",
        "[2026-01-01 12:00:00.000 +9 0x1 INFO OETServer::AddTrackerCB] [1] Add new tracker: (4), connection type: 1\r\n",
        "[2026-01-01 12:00:02.000 +9 0x1 INFO OETServer::RemoveTrackerCB] [1] Remove tracker (4), connection type: 1, power state:21 \r\n",
        "[2026-01-01 13:10:00.000 +9 0x1 INFO OETServer::AddTrackerCB] [1] Found old tracker instance, resume it. ID: 4, connection type: 1\r\n",
        "[2026-01-01 13:10:00.005 +9 0x1 INFO OETServer::DeviceStatusToVHServer] [1] display index: 2, device index: 4, connected: 1, tracking status: 5, charging: 0, percentage: 0, map ID: 0, map status: 0, has map: 1, map state: 0, is host: 0, bIsConnectedOnUSB: 0, has new fw: 0, is unpaired: 0, last update time: 0, error code: -1, indicator event: 0, indicator value: 0\r\n",
        "[2026-01-01 13:10:03.000 +9 0x1 INFO Tracker::CopyFromDriverThreadProc] [1] (SteamVR: 6)(4)[1]Pose status is changed: Pose data - status: 2, pos: (0.000000, 0.000000, 0.000000), rotation: (0.000000, 0.000000, 0.000000, w 1.000000), vel: (0.000000, 0.000000, 0.000000), angular vel: (0.000000, 0.000000, 0.000000) \r\n",
        "[2026-01-01 13:38:00.000 +9 0x1 INFO Tracker::CopyFromDriverThreadProc] [1] (SteamVR: 6)(4)[2]Pose status is changed: Pose data - status: 4, pos: (0.000000, 0.000000, 0.000000), rotation: (0.000000, 0.000000, 0.000000, w 1.000000), vel: (0.000000, 0.000000, 0.000000), angular vel: (0.000000, 0.000000, 0.000000) \r\n",
        "[2026-01-01 13:51:08.000 +9 0x1 INFO Tracker::CopyFromDriverThreadProc] [1] (SteamVR: 6)(4)[3]Pose status is changed: Pose data - status: 2, pos: (0.000000, 0.000000, 0.000000), rotation: (0.000000, 0.000000, 0.000000, w 1.000000), vel: (0.000000, 0.000000, 0.000000), angular vel: (0.000000, 0.000000, 0.000000) \r\n",
        "[2026-01-01 13:51:19.000 +9 0x1 INFO OETServer::RemoveTrackerCB] [1] Remove tracker (4), connection type: 1, power state:11 \r\n",
    );
    let bytes: Vec<_> = source.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let result = replay_with_flush(
        &[ReplayFile {
            name: "ViveTrackerServer_20260101.txt",
            bytes: &bytes,
        }],
        EngineConfig::default(),
        60,
    );
    let [summary] = result.summaries.as_slice() else {
        panic!("expected one day of summary results");
    };
    assert_eq!(summary.source.lines, 8);
    let tracker = summary
        .trackers
        .iter()
        .find(|row| row.slots == [4])
        .expect("tracker 4 should have a summary row");
    assert_eq!(tracker.sessions, 2);
    assert_eq!(tracker.losses, 1);
    assert_eq!(tracker.long_losses, 1);
}
