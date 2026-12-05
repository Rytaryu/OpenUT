use openut_runtime::{IdentifyCompletion, LogKind, Output, SlotPhase};

use super::{TrackerEvents, pair, pose, text};

#[test]
fn every_decoded_device_information_field_can_start_the_quiet_period() {
    for field in [
        "NADS",
        "NASS",
        "NASI",
        "NAPI",
        "NAV1invalid",
        "NARI",
        "NAGN",
        "NANA",
        "NADN",
        "NADI",
    ] {
        let mut tracker = TrackerEvents::new();
        tracker.start(0);
        tracker.report(&pair(0, 0, 1, false));
        tracker.report(&text(300, 0, 1, field.as_bytes()));
        assert!(tracker.advance_to(2_300).is_empty(), "{field}");
        assert_eq!(tracker.runtime.snapshot().slots[0], SlotPhase::Identifying);
        let completion = tracker.advance_to(2_301);
        assert!(
            completion.iter().any(|item| matches!(
                item,
                Output::Log(log) if log.at_ms == 2_300 && log.kind == LogKind::IdentifyCompleted {
                    reason: IdentifyCompletion::QuietPeriod,
                    elapsed_ms: 2_300,
                }
            )),
            "{field}"
        );
        assert!(
            completion
                .iter()
                .all(|item| !matches!(item, Output::Send(_)))
        );
    }
}

#[test]
fn pose_and_non_identity_text_cannot_replace_device_information() {
    let mut tracker = TrackerEvents::new();
    let mut trace = tracker.start(0);
    trace.extend(tracker.report(&pair(0, 0, 1, false)));
    trace.extend(tracker.report(&pose(100, 0, 1, 0, 2)));
    for (offset, payload) in [b"WS".as_slice(), b"WC1", b"P61:1", b"not-identity"]
        .into_iter()
        .enumerate()
    {
        trace.extend(tracker.report(&text(200 + offset as u64 * 100, 0, 1, payload)));
    }
    trace.extend(tracker.advance_to(30_000));
    assert_eq!(tracker.runtime.snapshot().slots[0], SlotPhase::Identifying);
    assert!(tracker.runtime.snapshot().identify_stalled[0]);
    assert!(trace.iter().all(|item| !matches!(item, Output::Send(_))));
}

#[test]
fn repeated_identical_information_extends_the_wait_and_late_nazz_clears_the_hint() {
    let mut tracker = TrackerEvents::new();
    tracker.start(0);
    tracker.report(&pair(0, 0, 1, false));
    tracker.advance_to(20_001);
    assert!(tracker.runtime.snapshot().identify_stalled[0]);
    tracker.report(&text(25_000, 0, 1, b"NADSsynthetic-repeat"));
    tracker.report(&text(26_000, 0, 1, b"NADSsynthetic-repeat"));
    assert!(tracker.advance_to(27_001).is_empty());
    assert_eq!(tracker.runtime.snapshot().slots[0], SlotPhase::Identifying);
    let end = tracker.report(&text(27_100, 0, 1, b"NAZZ"));
    assert!(end.iter().any(|item| matches!(
        item, Output::Log(log) if log.at_ms == 27_100 && matches!(log.kind,
            LogKind::IdentifyCompleted { reason: IdentifyCompletion::EndMarker, .. })
    )));
    assert!(!tracker.runtime.snapshot().identify_stalled[0]);
}
