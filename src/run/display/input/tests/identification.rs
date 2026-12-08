use openut_runtime::{IdentifyCompletion, LogKind, Output, SlotPhase};

use super::{TrackerEvents, pair, pose, text};

#[test]
fn no_decoded_device_information_field_can_complete_identification_without_nazz() {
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
        let mut trace = tracker.advance_to(30_000);
        assert_eq!(tracker.runtime.snapshot().slots[0], SlotPhase::Identifying);
        assert!(trace.iter().all(|item| !matches!(item, Output::Send(_))));
        assert!(!trace.iter().any(|item| matches!(
            item,
            Output::Log(log) if matches!(log.kind, LogKind::IdentifyCompleted { .. })
        )));
        let completion = tracker.report(&text(30_100, 0, 1, b"NAZZ"));
        assert!(
            completion.iter().any(|item| matches!(
                item,
                Output::Log(log) if log.at_ms == 30_100 && log.kind == LogKind::IdentifyCompleted {
                    reason: IdentifyCompletion::EndMarker,
                    elapsed_ms: 30_100,
                }
            )),
            "{field}"
        );
        assert!(
            completion
                .iter()
                .all(|item| !matches!(item, Output::Send(_)))
        );
        trace.extend(tracker.advance_to(32_000));
        assert!(
            trace.iter().any(|item| matches!(item, Output::Send(_))),
            "{field}"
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
fn repeated_information_keeps_waiting_and_late_nazz_clears_the_hint() {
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

#[test]
fn decoded_identity_fields_are_counted_once_in_the_preparation_log() {
    for include_firmware in [false, true] {
        let mut tracker = TrackerEvents::new();
        let mut trace = tracker.start(0);
        trace.extend(tracker.report(&pair(0, 0, 1, false)));
        for payload in [
            b"NANAsynthetic-name".as_slice(),
            b"NADSsynthetic-identity",
            b"NASSsynthetic-status",
            b"NASIsynthetic-info",
            b"NAPIsynthetic-product",
            b"NARIsynthetic-revision",
            b"NAGNsynthetic-region",
        ] {
            trace.extend(tracker.report(&text(100, 0, 1, payload)));
        }
        if include_firmware {
            trace.extend(tracker.report(&text(100, 0, 1, b"NAV11.2.3")));
        }
        trace.extend(tracker.advance_to(20_001));
        assert!(trace.iter().all(|item| !matches!(item, Output::Send(_))));
        let hints: Vec<_> = trace
            .iter()
            .filter_map(|item| match item {
                Output::Log(log) if matches!(log.kind, LogKind::IdentifyStalled { .. }) => {
                    Some(log)
                }
                _ => None,
            })
            .collect();
        assert_eq!(hints.len(), 1);
        assert_eq!(hints[0].at_ms, 20_000);
        assert_eq!(
            hints[0].kind,
            LogKind::IdentifyStalled {
                field_count: if include_firmware { 8 } else { 7 },
                since_last_field_ms: Some(19_900),
            }
        );
        assert!(!hints[0].to_string().contains("synthetic"));
    }
}
