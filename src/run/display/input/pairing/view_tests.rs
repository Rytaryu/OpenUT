//! PV-2 card removal through decoded power/reset notices, before RF disconnect.

use super::*;
use crate::run::display::input::tests::{pair, pose, text};

#[test]
fn departure_notice_removes_card_immediately_and_old_pose_cannot_restore_it() {
    for notice in [b"APF".as_slice(), b"APR".as_slice()] {
        let mut tracker = TrackerEvents::trial();
        tracker.enable_pairing();
        tracker.start(0);
        tracker.set_pairing_allowed(0, Ok(()));
        for report in [
            pair(1, 0, 1, false),
            text(2, 0, 1, b"NADSsynthetic-view-first-1001"),
            pair(3, 1, 2, false),
            text(4, 1, 2, b"NADSsynthetic-view-second-1002"),
        ] {
            tracker.report(&report);
        }
        let cards = |tracker: &TrackerEvents| {
            tracker
                .pairing_view()
                .trackers
                .iter()
                .map(|row| (row.slot.number(), row.conn))
                .collect::<Vec<_>>()
        };
        let before = cards(&tracker);
        assert_eq!(before.iter().map(|row| row.0).collect::<Vec<_>>(), [0, 1]);
        let connection = tracker.current().connections[0];
        let result = tracker.report(&text(10, 0, 1, notice));
        assert_eq!(
            tracker.current().connections[0],
            connection,
            "a notice must not fake the later RF disconnect"
        );
        assert_eq!(cards(&tracker), [before[1]]);
        assert_eq!(
            tracker.pairing_view().free,
            3,
            "departure does not clear the pairing registration"
        );
        assert!(!result.iter().any(|output| matches!(output,
            Output::Send(send) if send.id() == CommandId::Dc03a)));
        tracker.report(&pose(11, 0, 1, 1, 2));
        assert_eq!(cards(&tracker), [before[1]]);
        tracker.report(&pair(12, 0, 1, true));
        tracker.report(&pair(13, 0, 3, false));
        tracker.report(&text(14, 0, 3, b"NADSsynthetic-view-first-1001"));
        let after = cards(&tracker);
        assert_eq!(after.iter().map(|row| row.0).collect::<Vec<_>>(), [1, 0]);
        assert_eq!(after[0], before[1]);
        assert_ne!(
            after[1].1, before[0].1,
            "a reconnect is a new card even when its serial is unchanged"
        );
    }
}
