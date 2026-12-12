use openut_core::tracker::Serial;
use openut_dongle::decode::SlotStatus;
use openut_dongle::record::RawReport;
use openut_runtime::pairing::{
    PairingAction, PairingState, PairingTrackerView, PairingView, UnpairEntry, UnpairKind,
};
use openut_runtime::{DropReason, Send, SendKind};

use crate::run::display::TrackingDisplay;
use crate::run::display::input::tests::{pair, text};

use super::*;

const TRACKER_SLOT: usize = 2;
const EARLY_IDENTITY: &[u8] = b"NADSsynthetic-earlier";
const KNOWN_IDENTITY: &[u8] = b"NADSsynthetic-known";

fn tracker() -> TrackerEvents {
    let mut tracker = TrackerEvents::trial();
    tracker.enable_pairing();
    tracker.start(0);
    assert!(tracker.set_pairing_allowed(0, Ok(())).is_empty());
    tracker
}

fn admitted(tracker: &mut TrackerEvents) -> Send {
    tracker.report(&pair(1, 2, 1, false));
    tracker.report(&text(2, 2, 1, KNOWN_IDENTITY));
    tracker.report(&text(2, 2, 1, b"NAZZ"));
    let action = tracker_row(tracker, TRACKER_SLOT)
        .unpair_action()
        .expect("known synthetic tracker has an action");
    pairing_send(
        tracker.pairing_input(3, PairingInput::Action(action)),
        CommandId::Dc03e,
    )
}

fn admitted_two_slots(tracker: &mut TrackerEvents) -> [Send; 2] {
    tracker.report(&pair(1, 1, 1, false));
    tracker.report(&text(2, 1, 1, b"NADSsynthetic-first-1111"));
    tracker.report(&text(2, 1, 1, b"NAZZ"));
    tracker.report(&pair(3, 2, 2, false));
    tracker.report(&text(4, 2, 2, b"NADSsynthetic-second-2222"));
    tracker.report(&text(4, 2, 2, b"NAZZ"));
    [(5, 1), (6, 2)].map(|(at_ms, index)| {
        let action = tracker_row(tracker, index)
            .unpair_action()
            .expect("known synthetic tracker has an action");
        pairing_send(
            tracker.pairing_input(at_ms, PairingInput::Action(action)),
            CommandId::Dc03e,
        )
    })
}

fn pairing_row(view: &PairingView, index: usize) -> &PairingTrackerView {
    view.trackers
        .iter()
        .find(|row| row.slot.index() == index)
        .expect("synthetic tracker has a live pairing card")
}

fn tracker_row(tracker: &TrackerEvents, index: usize) -> PairingTrackerView {
    pairing_row(&tracker.pairing_view(), index).clone()
}

fn pairing_send(outputs: Vec<Output>, id: CommandId) -> Send {
    outputs
        .into_iter()
        .find_map(|output| match output {
            Output::Send(send) if send.id() == id => Some(send),
            _ => None,
        })
        .unwrap_or_else(|| panic!("expected {id:?}"))
}

fn empty_slots() -> [SlotStatus; Slot::COUNT] {
    [SlotStatus {
        status: 3,
        timeout_ms: 0,
        flags: 0,
    }; Slot::COUNT]
}

fn rf_status(at_ms: u64, slots: [SlotStatus; Slot::COUNT]) -> RawReport {
    let mut bytes = vec![0x1e, 29, 0, 0, 0, 0, 0, 0, 0];
    for slot in slots {
        bytes.push(slot.status);
        bytes.extend(slot.timeout_ms.to_le_bytes());
        bytes.push(slot.flags);
    }
    RawReport {
        mono_us: at_ms * 1_000,
        wall_ms: 0,
        bytes,
    }
}

#[test]
fn registration_snapshot_needs_a_live_report_before_showing_connected() {
    use crate::run::display::input::tests::pose;

    let mut tracker = tracker();
    let mut slots = empty_slots();
    for index in [0, 1, 3] {
        slots[index] = SlotStatus {
            status: 8,
            timeout_ms: 0,
            flags: 50,
        };
    }
    assert!(tracker.report(&rf_status(1, slots)).is_empty());
    let view = tracker.pairing_view();
    assert!(view.trackers.is_empty());
    assert_eq!(view.free, 2);
    assert!(view.offline.is_empty());
    tracker.report(&text(2, 1, 2, b"NADSsynthetic-text-only"));
    let view = tracker.pairing_view();
    assert_eq!(view.trackers.len(), 1);
    assert_eq!(view.trackers[0].slot, Slot::new(1).unwrap());
    assert_eq!(
        view.trackers[0].conn,
        tracker.current().connections[1].unwrap()
    );
    tracker.report(&pair(3, 0, 1, false));
    tracker.report(&pose(4, 1, 2, 1, 2));
    let view = tracker.pairing_view();
    assert_eq!(view.trackers.len(), 2);
    for index in [0, 1] {
        assert_eq!(
            pairing_row(&view, index).conn,
            tracker.current().connections[index].unwrap()
        );
    }
    assert!(!view.trackers.iter().any(|row| row.slot.index() == 3));
    assert_eq!(view.free, 2);
    assert!(view.offline.is_empty());
}

#[test]
fn unsolicited_rf_reports_do_not_disconnect_a_live_pair_or_attached_pose() {
    use crate::run::display::input::tests::pose;

    for attached_pose in [false, true] {
        let mut tracker = tracker();
        if attached_pose {
            tracker.report(&pose(1, 2, 1, 1, 2));
        } else {
            tracker.report(&pair(1, 2, 1, false));
        }
        let connection = tracker.current().connections[TRACKER_SLOT];
        assert!(connection.is_some());
        for (index, (status, flags)) in [(5, 50), (6, 54), (4, 50), (3, 0), (8, 0)]
            .into_iter()
            .enumerate()
        {
            let mut slots = empty_slots();
            slots[TRACKER_SLOT] = SlotStatus {
                status,
                timeout_ms: 0,
                flags,
            };
            let output = tracker.report(&rf_status(2 + index as u64, slots));
            assert!(
                !output
                    .iter()
                    .any(|output| matches!(output, Output::Send(_)))
            );
            assert_eq!(tracker.current().connections[TRACKER_SLOT], connection);
            assert_eq!(Some(tracker_row(&tracker, TRACKER_SLOT).conn), connection);
        }
        tracker.report(&pair(20, 2, 1, true));
        assert_eq!(tracker.current().connections[TRACKER_SLOT], None);
        assert!(tracker.pairing_view().trackers.is_empty());
        assert_eq!(tracker.pairing_view().free, 5);
        // A stale registration hint and old endpoint pose cannot revive an unpaired tracker.
        let mut slots = empty_slots();
        slots[TRACKER_SLOT] = SlotStatus {
            status: 8,
            timeout_ms: 0,
            flags: 50,
        };
        tracker.report(&rf_status(21, slots));
        tracker.report(&pose(22, 2, 1, 2, 2));
        assert_eq!(tracker.current().connections[TRACKER_SLOT], None);
        let view = tracker.pairing_view();
        assert!(view.trackers.is_empty());
        assert_eq!(view.free, 4);
        assert!(view.offline.is_empty());
    }
}

#[test]
fn attached_text_and_pose_immediately_offer_only_unnamed_unpairing() {
    use crate::run::display::input::tests::pose;

    for first in [text(1, 2, 1, EARLY_IDENTITY), pose(1, 2, 1, 200, 2)] {
        let mut tracker = tracker();
        let mut trace = tracker.report(&first);
        let connection = tracker.current().connections[TRACKER_SLOT];
        assert!(connection.is_some());
        assert!(trace.iter().any(|output| matches!(
            output,
            Output::Event(Event::TrackerAdded { tracker, .. }) if *tracker == TrackerKey(2)
        )));
        let view = tracker.pairing_view();
        let row = pairing_row(&view, TRACKER_SLOT);
        assert_eq!(row.unpair, UnpairEntry::Unnamed);
        assert!(matches!(
            row.unpair_action(),
            Some(PairingAction::Unpair {
                kind: UnpairKind::Unnamed,
                ..
            })
        ));
        assert!(row.serial.is_none());
        assert!(!row.pending);

        trace.extend(tracker.report(&text(2, 2, 1, KNOWN_IDENTITY)));
        trace.extend(tracker.report(&text(3, 2, 1, b"NAZZ")));
        trace.extend(tracker.report(&pose(4, 2, 1, 201, 2)));
        trace.extend(tracker.advance_to(5_000));
        assert_eq!(tracker.current().connections[TRACKER_SLOT], connection);
        let view = tracker.pairing_view();
        assert_eq!(
            pairing_row(&view, TRACKER_SLOT).unpair,
            UnpairEntry::Unnamed
        );
        assert!(pairing_row(&view, TRACKER_SLOT).serial.is_none());
        assert!(!trace.iter().any(|output| matches!(output, Output::Send(_))));

        let action = pairing_row(&view, TRACKER_SLOT).unpair_action().unwrap();
        let send = pairing_send(
            tracker.pairing_input(5_001, PairingInput::Action(action)),
            CommandId::Dc03e,
        );
        assert!(matches!(
            send.kind,
            SendKind::Pairing(intent) if intent.slot == Some(Slot::new(2).unwrap())
        ));
    }
}

#[test]
fn a_fresh_pair_after_attached_wifi_wait_restores_trusted_identity() {
    let mut tracker = tracker();
    let mut trace = tracker.report(&text(1, 2, 1, EARLY_IDENTITY));
    let attached = tracker.current().connections[TRACKER_SLOT];
    assert_eq!(
        tracker_row(&tracker, TRACKER_SLOT).unpair,
        UnpairEntry::Unnamed
    );

    trace.extend(tracker.report(&text(2, 2, 1, b"WS")));
    let slot = Slot::new(2).unwrap();
    assert_eq!(tracker.current().connections[TRACKER_SLOT], attached);
    assert!(!tracker.runtime.is_attached(slot));
    assert!(!tracker.runtime.has_connection_notice(slot));
    assert_eq!(
        tracker.runtime.snapshot().slots[TRACKER_SLOT],
        openut_runtime::SlotPhase::WaitingForWifi
    );
    let serial = tracker.report(&text(3, 2, 1, KNOWN_IDENTITY));
    assert!(serial.iter().any(|output| matches!(
        output,
        Output::Event(Event::SerialKnown { tracker, serial, firmware: None, .. })
            if *tracker == TrackerKey(2) && serial.0 == "synthetic-known"
    )));
    trace.extend(serial);
    let firmware = tracker.report(&text(4, 2, 1, b"NAV11.2.3"));
    assert!(firmware.iter().any(|output| matches!(
        output,
        Output::Event(Event::SerialKnown { tracker, serial, firmware: Some(version), .. })
            if *tracker == TrackerKey(2)
                && serial.0 == "synthetic-known"
                && version == "1.2.3"
    )));
    trace.extend(firmware);
    trace.extend(tracker.report(&text(5, 2, 1, b"NAZZ")));
    let view = tracker.pairing_view();
    assert_eq!(
        pairing_row(&view, TRACKER_SLOT).unpair,
        UnpairEntry::Unnamed
    );
    assert!(pairing_row(&view, TRACKER_SLOT).serial.is_none());
    assert_eq!(tracker.current().connections[TRACKER_SLOT], attached);

    trace.extend(tracker.report(&pair(6, 2, 1, false)));
    let fresh = tracker.current().connections[TRACKER_SLOT];
    assert!(fresh.is_some());
    assert_ne!(fresh, attached);
    assert!(tracker.runtime.has_connection_notice(slot));
    assert_eq!(
        tracker_row(&tracker, TRACKER_SLOT).unpair,
        UnpairEntry::None
    );
    trace.extend(tracker.report(&text(7, 2, 1, KNOWN_IDENTITY)));
    trace.extend(tracker.report(&text(7, 2, 1, b"NAZZ")));
    let view = tracker.pairing_view();
    assert_eq!(pairing_row(&view, TRACKER_SLOT).unpair, UnpairEntry::Named);
    assert_eq!(
        pairing_row(&view, TRACKER_SLOT)
            .serial
            .as_ref()
            .map(|serial| serial.0.as_str()),
        Some("synthetic-known")
    );
    assert!(!trace.iter().any(|output| matches!(output, Output::Send(_))));
}

#[test]
fn pairing_keeps_full_short_and_colliding_serials_only_in_the_typed_view() {
    let mut tracker = tracker();
    let report = b"NADSX8QZ";
    let serial = std::str::from_utf8(&report[4..]).expect("synthetic serial is ASCII");
    tracker.report(&pair(1, 2, 1, false));
    tracker.report(&text(2, 2, 1, report));
    tracker.report(&text(2, 2, 1, b"NAZZ"));
    tracker.report(&pair(3, 3, 3, false));
    tracker.report(&text(4, 3, 3, b"NADSsynthetic-longer-X8QZ"));
    tracker.report(&text(4, 3, 3, b"NAZZ"));
    let view = tracker.pairing_view();
    let slot = pairing_row(&view, TRACKER_SLOT);
    assert_eq!(slot.unpair, UnpairEntry::Named);
    assert!(slot.unpair_action().is_some());
    assert_eq!(
        slot.serial.as_ref().map(|serial| serial.0.as_str()),
        Some(serial)
    );
    assert_eq!(pairing_row(&view, 3).unpair, UnpairEntry::Named);
    assert_eq!(
        pairing_row(&view, 3)
            .serial
            .as_ref()
            .map(|serial| serial.0.as_str()),
        Some("synthetic-longer-X8QZ")
    );
    assert!(!format!("{view:?}").contains(serial));
    assert!(!format!("{view:?}").contains("synthetic-longer-X8QZ"));
}

#[test]
fn known_disconnected_row_keeps_guarded_unpairing_when_free_space_hides_offline_records() {
    let mut tracker = tracker();
    tracker.report(&pair(1, 2, 1, false));
    tracker.report(&text(2, 2, 1, KNOWN_IDENTITY));
    tracker.report(&text(2, 2, 1, b"NAZZ"));
    let slot = Slot::new(2).unwrap();
    let conn = tracker.current().connections[TRACKER_SLOT].unwrap();
    let revision = tracker.runtime.pairing().slot_revisions()[TRACKER_SLOT];
    assert!(
        tracker
            .pairing_input(3, PairingInput::Disconnected { slot, conn })
            .is_empty()
    );
    tracker
        .runtime
        .apply(3, openut_runtime::Input::Disconnected(slot));

    let view = tracker.pairing_view();
    assert!(view.trackers.is_empty());
    assert_eq!(view.free, 4);
    assert!(!view.waiting);
    assert!(view.offline.is_empty());
    let action = view
        .row_unpair_action(&Serial("synthetic-known".to_owned()))
        .expect("the main row retains its known disconnected registration");
    assert!(matches!(
        &action,
        PairingAction::Unpair { slot: actual, rev, kind: UnpairKind::Named(serial) }
            if *actual == slot && *rev == revision && serial.0 == "synthetic-known"
    ));
    let send = pairing_send(
        tracker.pairing_input(4, PairingInput::Action(action)),
        CommandId::Dc03e,
    );
    assert!(matches!(
        send.kind,
        SendKind::Pairing(intent) if intent.slot == Some(slot)
    ));
}

#[test]
fn an_attached_row_keeps_its_connection_for_explicit_power_off() {
    use openut_runtime::power::{PowerAction, PowerConfig};

    use crate::run::power_io::PowerRuntime;

    let mut tracker = tracker();
    let trace = tracker.report(&text(1, 2, 1, EARLY_IDENTITY));
    assert!(!trace.iter().any(|output| matches!(output, Output::Send(_))));
    let slot = Slot::new(2).unwrap();
    let connection = tracker.setup_connections()[TRACKER_SLOT].unwrap();
    let mut power = PowerRuntime::new(PowerConfig::default());
    power.set_allowed(2, Ok(()));
    power.update_connections(2, &tracker);
    assert!(power.take_sends().is_empty());
    power.action(
        3,
        PowerAction::Off {
            slot,
            conn: connection.conn,
        },
    );
    let sends = power.take_sends();
    assert_eq!(sends.len(), 1);
    assert_eq!(sends[0].id(), CommandId::Tc41);
    assert_eq!(sends[0].target, connection.target);
    assert_eq!(sends[0].conn, connection.conn);
}

#[test]
fn named_unpair_identity_requires_the_current_slots_own_pair_and_identification_reports() {
    let mut tracker = tracker();
    tracker.report(&text(1, 2, 1, EARLY_IDENTITY));
    let observed = tracker.pairing_view();
    assert!(pairing_row(&observed, TRACKER_SLOT).serial.is_none());
    assert_eq!(
        pairing_row(&observed, TRACKER_SLOT).unpair,
        UnpairEntry::Unnamed
    );
    tracker.report(&pair(2, 2, 1, false));
    assert!(tracker_row(&tracker, TRACKER_SLOT).serial.is_none());
    let connected = tracker.current();
    assert_eq!(
        tracker_row(&tracker, TRACKER_SLOT).unpair,
        UnpairEntry::None
    );
    tracker.report(&text(3, 2, 1, KNOWN_IDENTITY));
    tracker.report(&text(3, 2, 1, b"NAZZ"));
    assert_eq!(
        tracker_row(&tracker, TRACKER_SLOT)
            .serial
            .as_ref()
            .map(|serial| serial.0.as_str()),
        Some("synthetic-known")
    );
    tracker.report(&pair(4, 2, 1, false));
    assert_ne!(
        tracker.current().connections[TRACKER_SLOT],
        connected.connections[TRACKER_SLOT],
    );
    assert!(
        tracker_row(&tracker, TRACKER_SLOT)
            .unpair_action()
            .is_none()
    );

    tracker.report(&pair(5, 2, 2, false));
    tracker.report(&text(6, 2, 1, EARLY_IDENTITY));
    tracker.report(&pair(7, 2, 1, true));
    assert!(tracker_row(&tracker, TRACKER_SLOT).serial.is_none());
    assert_eq!(
        tracker_row(&tracker, TRACKER_SLOT).unpair,
        UnpairEntry::None
    );
    tracker.advance_to(2_006);
    let unidentified = tracker_row(&tracker, TRACKER_SLOT);
    assert!(unidentified.pending);
    assert_eq!(unidentified.unpair, UnpairEntry::None);
}

#[test]
fn input_status_does_not_supply_an_unidentified_feature_query_reply() {
    let mut tracker = tracker();
    let query = pairing_send(
        tracker.pairing_input(1, PairingInput::Action(PairingAction::Open)),
        CommandId::Dc04,
    );
    tracker.outcome(2, &query, SendOutcome::Sent);
    let outputs = tracker.report(&rf_status(3, empty_slots()));
    assert!(outputs.is_empty());
    assert_eq!(tracker.pairing_view().state, PairingState::Opening);
    tracker.advance_to(1_003);
    assert_eq!(
        tracker.pairing_view().notice,
        Some(PairingNotice::OpenFailed)
    );
}

#[test]
fn an_open_pairing_flow_stays_pending_until_nazz_even_after_the_old_timeout() {
    fn command(output: Vec<Output>, id: CommandId) -> PairingSend {
        let send = pairing_send(output, id);
        let SendKind::Pairing(send) = send.kind else {
            panic!("expected a synthetic pairing command");
        };
        send
    }

    for marker_at in [620, 5_000, 30_000] {
        let mut tracker = tracker();
        let request = command(
            tracker.pairing_input(0, PairingInput::Action(PairingAction::Open)),
            CommandId::Dc04,
        );
        tracker.pairing_input(
            0,
            PairingInput::SendOutcome {
                send: request,
                outcome: SendOutcome::Sent,
            },
        );
        let open = command(
            tracker.pairing_input(
                0,
                PairingInput::QueryReply {
                    seq: request.seq,
                    slots: empty_slots(),
                },
            ),
            CommandId::Dc03a,
        );
        tracker.pairing_input(
            0,
            PairingInput::SendOutcome {
                send: open,
                outcome: SendOutcome::Sent,
            },
        );
        assert_eq!(tracker.pairing_view().state, PairingState::Open);
        tracker.report(&pair(0, 2, 1, false));
        for payload in [
            b"NANA".as_slice(),
            b"NASS",
            b"NASI",
            b"NAPI",
            b"NARI",
            b"NAGN",
        ] {
            tracker.report(&text(100, 2, 1, payload));
        }
        tracker.report(&text(300, 2, 1, KNOWN_IDENTITY));
        tracker.report(&text(500, 2, 1, b"NAV11.2.3"));
        let pending = tracker_row(&tracker, TRACKER_SLOT);
        assert!(pending.pending);
        assert!(pending.serial.is_none());
        assert!(pending.unpair_action().is_none());

        for at_ms in [2_500, 2_501, 5_000, 20_001, 29_999] {
            if at_ms >= marker_at {
                break;
            }
            let output = tracker.advance_to(at_ms);
            assert!(output.iter().all(|item| !matches!(item, Output::Send(_))));
            let waiting = tracker_row(&tracker, TRACKER_SLOT);
            assert!(waiting.pending);
            assert!(waiting.serial.is_none());
            assert!(waiting.unpair_action().is_none());
        }
        tracker.report(&text(marker_at, 2, 1, b"NAZZ"));
        let identified = tracker_row(&tracker, TRACKER_SLOT);
        assert!(!identified.pending);
        assert_eq!(identified.unpair, UnpairEntry::Named);
        assert_eq!(
            identified.serial.as_ref().map(|serial| serial.0.as_str()),
            Some("synthetic-known")
        );
    }
}

#[test]
fn a_pair_without_identity_keeps_pending_after_the_preparation_advice() {
    let mut tracker = tracker();
    let mut outputs = tracker.report(&pair(0, 2, 1, false));
    outputs.extend(tracker.advance_to(30_000));
    assert!(
        outputs
            .iter()
            .all(|output| !matches!(output, Output::Send(_)))
    );
    let pending = tracker_row(&tracker, TRACKER_SLOT);
    assert!(pending.pending);
    assert!(pending.serial.is_none());
    assert!(pending.unpair_action().is_none());
    assert_eq!(
        outputs
            .iter()
            .filter(|output| matches!(output, Output::Event(Event::IdentifyStalled { .. })))
            .count(),
        1
    );
}

#[test]
fn parallel_unpairs_confirm_only_the_slot_whose_reply_finished() {
    let mut tracker = tracker();
    let [first, second] = admitted_two_slots(&mut tracker);
    let first_conn = tracker.current().connections[1];
    assert!(first_conn.is_some());
    assert!(tracker.outcome(7, &first, SendOutcome::Sent).is_empty());
    assert!(tracker.outcome(8, &second, SendOutcome::Sent).is_empty());

    // Completing slot 2 must not apply its result to slot 1's sent command.
    let detached = tracker.report(&pair(9, 2, 2, true));
    assert_eq!(
        detached,
        [
            unpair_evidence(Slot::new(2).unwrap()),
            Output::Event(Event::TrackerRemoved {
                tracker: TrackerKey(2),
                usb: false,
            }),
        ]
    );
    assert_eq!(tracker.current().connections[1], first_conn);
    assert!(tracker.current().connections[2].is_none());

    // The remaining slot can still finish through its own serialized query.
    let query = pairing_send(tracker.advance_to(1_008), CommandId::Dc04);
    let SendKind::Pairing(intent) = query.kind else {
        panic!("pairing query");
    };
    assert!(tracker.outcome(1_009, &query, SendOutcome::Sent).is_empty());
    let confirmed = tracker.pairing_input(
        1_010,
        PairingInput::QueryReply {
            seq: intent.seq,
            slots: empty_slots(),
        },
    );
    assert_eq!(
        confirmed,
        [
            unpair_evidence(Slot::new(1).unwrap()),
            Output::Event(Event::TrackerRemoved {
                tracker: TrackerKey(1),
                usb: false,
            }),
        ]
    );
    assert!(tracker.current().connections[1].is_none());
    assert!(
        tracker
            .outcome(1_011, &second, SendOutcome::Sent)
            .is_empty()
    );
}

#[test]
fn parallel_early_detaches_and_replacements_follow_only_their_own_receipt() {
    let mut tracker = tracker();
    let [first, second] = admitted_two_slots(&mut tracker);
    let previous = tracker.current().connections;
    for report in [pair(7, 1, 1, true), pair(8, 2, 2, true)] {
        assert!(tracker.report(&report).iter().all(|output| {
            !belongs_to(output, TrackerKey(1)) && !belongs_to(output, TrackerKey(2))
        }));
    }
    for report in [
        pair(9, 1, 3, false),
        text(10, 1, 3, b"NADSsynthetic-replacement-3333"),
        pair(11, 2, 4, false),
        text(12, 2, 4, b"NADSsynthetic-replacement-4444"),
    ] {
        assert!(tracker.report(&report).iter().all(|output| {
            !belongs_to(output, TrackerKey(1)) && !belongs_to(output, TrackerKey(2))
        }));
    }
    let replacements = tracker.current().connections;
    for index in [1, 2] {
        assert!(replacements[index].is_some());
        assert_ne!(replacements[index], previous[index]);
    }

    let dropped = tracker.outcome(13, &second, SendOutcome::Dropped(DropReason::SlotChanged));
    assert!(matches!(
        dropped.as_slice(),
        [
            Output::Event(Event::TrackerRemoved {
                tracker: TrackerKey(2),
                ..
            }),
            Output::Event(Event::TrackerAdded {
                tracker: TrackerKey(2),
                ..
            }),
            Output::Event(Event::SerialKnown {
                tracker: TrackerKey(2),
                ..
            }),
        ]
    ));
    let sent = tracker.outcome(14, &first, SendOutcome::Sent);
    assert_eq!(sent.first(), Some(&unpair_evidence(Slot::new(1).unwrap())));
    assert!(matches!(
        &sent[1..],
        [
            Output::Event(Event::TrackerRemoved {
                tracker: TrackerKey(1),
                ..
            }),
            Output::Event(Event::TrackerAdded {
                tracker: TrackerKey(1),
                ..
            }),
            Output::Event(Event::SerialKnown {
                tracker: TrackerKey(1),
                ..
            }),
        ]
    ));
    assert_eq!(tracker.current().connections, replacements);
    for report in [pair(15, 1, 1, true), pair(16, 2, 2, true)] {
        assert!(tracker.report(&report).is_empty());
    }
    assert!(tracker.outcome(17, &first, SendOutcome::Sent).is_empty());
    assert!(tracker.outcome(18, &second, SendOutcome::Sent).is_empty());
    assert_eq!(tracker.current().connections, replacements);
}

#[test]
fn early_raw_detach_invalidates_the_slot_before_the_send_receipt() {
    for (outcome, user_caused) in [
        (SendOutcome::Sent, true),
        (SendOutcome::Dropped(DropReason::SlotChanged), false),
    ] {
        let mut tracker = tracker();
        let command = admitted(&mut tracker);
        let revision = tracker.current().slot_revisions[TRACKER_SLOT];
        let early = tracker.report(&pair(4, 2, 1, true));
        assert!(
            tracker.current().slot_revisions[TRACKER_SLOT].0 > revision.0
                && tracker.current().connections[TRACKER_SLOT].is_none()
        );
        assert!(early.iter().all(|output| !matches!(
            output,
            Output::Event(Event::PcCommand { .. } | Event::TrackerRemoved { .. })
        )));

        let receipt = tracker.outcome(5, &command, outcome);
        let mut expected = Vec::new();
        if user_caused {
            expected.push(unpair_evidence(Slot::new(2).unwrap()));
        }
        expected.push(Output::Event(Event::TrackerRemoved {
            tracker: TrackerKey(2),
            usb: false,
        }));
        assert_eq!(receipt, expected);
        assert!(tracker.report(&text(6, 2, 1, KNOWN_IDENTITY)).is_empty());
        assert!(tracker.current().connections[TRACKER_SLOT].is_none());
    }
}

#[test]
fn feature_reply_can_confirm_unpair_without_a_tracker_detach_report() {
    let mut tracker = tracker();
    let command = admitted(&mut tracker);
    assert!(tracker.outcome(4, &command, SendOutcome::Sent).is_empty());
    let query = pairing_send(tracker.advance_to(1_005), CommandId::Dc04);
    let SendKind::Pairing(query_intent) = query.kind else {
        panic!("pairing request");
    };
    assert!(tracker.outcome(1_006, &query, SendOutcome::Sent).is_empty());
    let confirmed = tracker.pairing_input(
        1_007,
        PairingInput::QueryReply {
            seq: query_intent.seq,
            slots: empty_slots(),
        },
    );
    assert_eq!(
        confirmed,
        [
            unpair_evidence(Slot::new(2).unwrap()),
            Output::Event(Event::TrackerRemoved {
                tracker: TrackerKey(2),
                usb: false,
            }),
        ]
    );
    assert!(tracker.current().connections[TRACKER_SLOT].is_none());
}

#[test]
fn confirmed_unpair_drops_the_same_actual_main_and_calibration_rows() {
    use crate::hub_camera_rate::{CameraRate, Source};
    use crate::run::frequency::FrequencySettings;
    use crate::run::pairing_io::{channel, publish_display};

    let mut tracker = TrackerEvents::trial();
    tracker.enable_pairing();
    let mut display = TrackingDisplay::new();
    display.apply(0, tracker.start(0));
    tracker.set_pairing_allowed(0, Ok(()));
    for raw in [
        pair(1, 2, 1, false),
        text(2, 2, 1, KNOWN_IDENTITY),
        text(3, 2, 1, b"NAZZ"),
    ] {
        display.apply(raw.mono_us / 1_000, tracker.report(&raw));
    }
    let (control, runtime) = channel(FrequencySettings::new(
        None,
        CameraRate::Hz60,
        Source::Default,
    ));
    let assert_projection = |tracker: &TrackerEvents, display: &TrackingDisplay, expected| {
        let view = tracker.pairing_view();
        let rows = display.calibration_rows(&view);
        publish_display(&runtime, display.model(), view, true);
        let published = control.snapshot().unwrap().display;
        assert_eq!(published.devices.len(), expected);
        assert_eq!(
            rows.iter()
                .map(|row| row.serial.clone())
                .collect::<Vec<_>>(),
            published
                .devices
                .iter()
                .map(|row| row.serial.clone())
                .collect::<Vec<_>>()
        );
    };
    assert_projection(&tracker, &display, 1);
    let action = tracker_row(&tracker, TRACKER_SLOT).unpair_action().unwrap();
    let command = pairing_send(
        tracker.pairing_input(4, PairingInput::Action(action)),
        CommandId::Dc03e,
    );
    assert!(
        tracker
            .pairing_view()
            .row_unpair_busy(&Serial("synthetic-known".to_owned()))
    );
    assert_projection(&tracker, &display, 1);
    display.apply(5, tracker.outcome(5, &command, SendOutcome::Sent));
    let query = pairing_send(tracker.advance_to(1_006), CommandId::Dc04);
    let SendKind::Pairing(intent) = query.kind else {
        panic!("pairing query")
    };
    display.apply(1_007, tracker.outcome(1_007, &query, SendOutcome::Sent));
    display.apply(
        1_008,
        tracker.pairing_input(
            1_008,
            PairingInput::QueryReply {
                seq: intent.seq,
                slots: empty_slots(),
            },
        ),
    );
    assert_eq!(
        display.model().devices.len(),
        1,
        "the raw roster retains identity history"
    );
    assert_projection(&tracker, &display, 0);
}

#[test]
fn intentional_detach_does_not_raise_the_unexpected_disconnect_notice() {
    for sent in [true, false] {
        let mut tracker = TrackerEvents::trial();
        tracker.enable_pairing();
        let mut display = TrackingDisplay::new();
        display.apply(0, tracker.start(0));
        tracker.set_pairing_allowed(0, Ok(()));
        display.apply(1, tracker.report(&pair(1, 2, 1, false)));
        display.apply(2, tracker.report(&text(2, 2, 1, KNOWN_IDENTITY)));
        display.apply(3, tracker.report(&text(3, 2, 1, b"NAZZ")));
        display.apply(1_004, tracker.advance_to(1_004));
        display.apply(10_000, tracker.advance_to(10_000));
        display.apply(35_000, tracker.advance_to(35_000));

        let action = tracker_row(&tracker, TRACKER_SLOT)
            .unpair_action()
            .expect("known synthetic tracker has an action");
        let send = pairing_send(
            tracker.pairing_input(40_000, PairingInput::Action(action)),
            CommandId::Dc03e,
        );
        display.apply(40_010, tracker.report(&pair(40_010, 2, 1, true)));
        let outcome = if sent {
            SendOutcome::Sent
        } else {
            SendOutcome::Dropped(DropReason::SlotChanged)
        };
        display.apply(40_011, tracker.outcome(40_011, &send, outcome));
        assert_eq!(
            display
                .apply(45_012, tracker.advance_to(45_012))
                .iter()
                .any(|notice| notice.contains("接続が切れました")),
            !sent
        );
    }
}

#[test]
fn a_stale_unpair_receipt_does_not_remove_a_replacement_tracker() {
    let mut tracker = tracker();
    let command = admitted(&mut tracker);
    let prior = tracker.current().connections[TRACKER_SLOT];
    tracker.report(&pair(4, 2, 2, false));
    let replacement = tracker.current().connections[TRACKER_SLOT];
    assert_ne!(prior, replacement);
    assert!(tracker.outcome(5, &command, SendOutcome::Sent).is_empty());
    let stale = tracker.report(&pair(6, 2, 1, true));
    assert!(stale.is_empty());
    assert_eq!(tracker.current().connections[TRACKER_SLOT], replacement);
}

#[test]
fn replacement_reports_follow_the_previous_occupants_unpair_receipt() {
    let mut tracker = TrackerEvents::trial();
    tracker.enable_pairing();
    let mut display = TrackingDisplay::new();
    display.apply(0, tracker.start(0));
    tracker.set_pairing_allowed(0, Ok(()));
    display.apply(1, tracker.report(&pair(1, 2, 1, false)));
    display.apply(2, tracker.report(&text(2, 2, 1, KNOWN_IDENTITY)));
    display.apply(3, tracker.report(&text(3, 2, 1, b"NAZZ")));
    display.apply(35_000, tracker.advance_to(35_000));

    let slot = Slot::new(2).unwrap();
    let action = tracker_row(&tracker, TRACKER_SLOT).unpair_action().unwrap();
    let command = pairing_send(
        tracker.pairing_input(40_000, PairingInput::Action(action)),
        CommandId::Dc03e,
    );
    let prior = tracker.current().connections[TRACKER_SLOT];
    for (at_ms, report) in [
        (40_010, pair(40_010, 2, 1, true)),
        (40_011, pair(40_011, 2, 2, false)),
        (
            40_012,
            text(40_012, 2, 2, b"NADSsynthetic-replacement-3210"),
        ),
    ] {
        let outputs = tracker.report(&report);
        assert!(
            outputs
                .iter()
                .all(|output| !belongs_to(output, TrackerKey(2)))
        );
        assert!(display.apply(at_ms, outputs).is_empty());
    }
    let replacement = tracker.current().connections[TRACKER_SLOT];
    assert!(replacement.is_some());
    assert_ne!(replacement, prior);

    let receipt = tracker.outcome(40_013, &command, SendOutcome::Sent);
    assert_eq!(receipt[0], unpair_evidence(slot));
    assert!(matches!(
        &receipt[1..],
        [
            Output::Event(Event::TrackerRemoved {
                tracker: TrackerKey(2),
                usb: false
            }),
            Output::Event(Event::TrackerAdded {
                tracker: TrackerKey(2),
                usb: false
            }),
            Output::Event(Event::SerialKnown {
                tracker: TrackerKey(2),
                ..
            }),
        ]
    ));
    assert_eq!(tracker.current().connections[TRACKER_SLOT], replacement);
    let mut notices = display.apply(40_013, receipt);
    notices.extend(display.apply(45_014, tracker.advance_to(45_014)));
    assert!(
        !notices
            .iter()
            .any(|notice| notice.contains("接続が切れました"))
    );
    assert!(
        display
            .lines()
            .iter()
            .any(|line| line.contains("3210") && !line.contains("未接続"))
    );
}

#[test]
fn hub_appearance_and_read_only_mode_do_not_emit_pairing_commands() {
    let mut tracker = tracker();
    tracker.pairing_input(1, PairingInput::Action(PairingAction::Open));
    assert!(
        tracker
            .set_pairing_allowed(2, Err(PairingBlock::HubRunning))
            .is_empty()
    );
    assert_eq!(tracker.pairing_view().state, PairingState::Stopped);
    assert_eq!(
        tracker.pairing_view().blocked,
        Some(PairingBlock::HubRunning)
    );
    assert!(!tracker.pairing_send_allowed());
    assert!(tracker.advance_to(1_010).is_empty());

    let mut unapproved = TrackerEvents::new();
    unapproved.enable_pairing();
    unapproved.start(0);
    assert!(unapproved.set_pairing_allowed(0, Ok(())).is_empty());
    assert!(
        unapproved
            .pairing_input(1, PairingInput::Action(PairingAction::Open))
            .is_empty()
    );
    assert_eq!(unapproved.pairing_view().state, PairingState::Stopped);
    assert_eq!(
        unapproved.pairing_view().blocked,
        Some(PairingBlock::FeatureUnavailable)
    );
    assert!(!unapproved.pairing_send_allowed());

    let mut hub_at_launch = TrackerEvents::new();
    hub_at_launch.enable_pairing();
    hub_at_launch.start(0);
    hub_at_launch.set_pairing_allowed(0, Err(PairingBlock::HubRunning));
    assert!(
        hub_at_launch
            .pairing_input(1, PairingInput::Action(PairingAction::Open))
            .is_empty()
    );
    assert_eq!(
        hub_at_launch.pairing_view().blocked,
        Some(PairingBlock::HubRunning)
    );
}

#[test]
fn latched_dongle_removal_clears_both_pending_unpair_connections_and_decoder() {
    let mut tracker = tracker();
    let _commands = admitted_two_slots(&mut tracker);
    let labels = [1, 2].map(|index| tracker.slots[index].as_ref().unwrap().label);
    assert_eq!(tracker.decoder.slot_hint(labels[0]), Some(1));
    assert_eq!(tracker.decoder.slot_hint(labels[1]), Some(2));
    assert_eq!(
        tracker.pairing_operations().1,
        [false, true, true, false, false]
    );

    let output = tracker.set_pairing_allowed(7, Err(PairingBlock::DongleStopped));
    assert!(output.contains(&Output::Event(Event::DongleRemoved)));
    assert!(
        !output
            .iter()
            .any(|output| matches!(output, Output::Send(_)))
    );
    assert!(!tracker.pairing_send_allowed());
    for at_ms in [8, 10_000] {
        assert!(tracker.advance_to(at_ms).is_empty());
        assert_eq!(
            tracker.pairing_view().blocked,
            Some(PairingBlock::DongleStopped)
        );
        assert!(tracker.current().connections.iter().all(Option::is_none));
        assert!(tracker.slots.iter().all(Option::is_none));
        for label in labels {
            assert_eq!(tracker.decoder.slot_hint(label), None);
        }
    }
}

#[test]
fn latched_safety_stops_keep_the_specific_pairing_reason_and_emit_no_commands() {
    for reason in [PairingBlock::CaptureOverflow, PairingBlock::HubAppeared] {
        let mut tracker = tracker();
        tracker.report(&pair(1, 2, 1, false));
        tracker.report(&text(2, 2, 1, KNOWN_IDENTITY));
        tracker.report(&text(2, 2, 1, b"NAZZ"));
        assert!(
            tracker_row(&tracker, TRACKER_SLOT)
                .unpair_action()
                .is_some()
        );
        tracker.pairing_input(3, PairingInput::Action(PairingAction::Open));
        let outputs = tracker.set_pairing_allowed(4, Err(reason));
        assert!(
            outputs
                .iter()
                .all(|output| !matches!(output, Output::Send(_)))
        );
        assert_eq!(tracker.pairing_view().state, PairingState::Stopped);
        assert_eq!(tracker.pairing_view().blocked, Some(reason));
        assert!(!tracker.pairing_send_allowed());
        let unpair = tracker_row(&tracker, TRACKER_SLOT)
            .unpair_action()
            .expect("keep the existing action available to explain the stop");
        for at in [5, 10_000] {
            for action in [PairingAction::Open, unpair.clone()] {
                let output = tracker.pairing_input(at, PairingInput::Action(action));
                assert!(
                    output
                        .iter()
                        .all(|output| !matches!(output, Output::Send(_)))
                );
                assert_eq!(tracker.pairing_view().blocked, Some(reason));
            }
        }
    }
}

#[test]
fn attached_serial_stays_out_of_pairing_view_and_cannot_survive_a_new_connection() {
    use crate::run::display::input::tests::pose;
    const SERIAL: &str = "SYNTHATTACHED0001";
    let mut tracker = tracker();
    let mut trace = tracker.report(&pose(1, 2, 1, 200, 2));
    let before = tracker_row(&tracker, TRACKER_SLOT);
    assert!(before.serial.is_none());
    let report = format!("NADS{SERIAL}");
    trace.extend(tracker.report(&text(2, 2, 1, report.as_bytes())));
    let seen = tracker_row(&tracker, TRACKER_SLOT);
    assert!(seen.serial.is_none());
    assert_eq!(seen.rev, before.rev);
    assert_eq!(seen.unpair_action(), before.unpair_action());
    assert_eq!(seen.unpair, UnpairEntry::Unnamed);
    assert!(!format!("{seen:?}").contains(SERIAL));
    trace.extend(tracker.report(&pair(3, 2, 1, true)));
    assert!(tracker.pairing_view().trackers.is_empty());
    trace.extend(tracker.report(&pair(4, 2, 1, false)));
    assert!(tracker_row(&tracker, TRACKER_SLOT).serial.is_none());
    assert!(!trace.iter().any(|output| matches!(output, Output::Send(_))));
}
