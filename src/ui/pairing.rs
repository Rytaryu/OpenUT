//! The UI carries the slot revision and identity from the rendered snapshot to the runtime.

use openut::language::Language;
use openut::text::{common, main_window};
use openut_core::tracker::Serial;
use openut_runtime::ConnId;
use openut_runtime::pairing::{
    PairingAction, PairingNotice, PairingOfflineView, PairingState, PairingTrackerView,
    PairingView, UnpairEntry,
};

/// The dialog repeats only unpair failures; main-window recovery copy stays separate.
pub(super) fn dialog_notice_text(
    language: Language,
    notice: Option<PairingNotice>,
) -> Option<&'static str> {
    match notice {
        Some(PairingNotice::TrackerChanged | PairingNotice::UnpairFailed) => {
            notice_text(language, notice, false)
        }
        _ => None,
    }
}

pub(super) fn notice_text(
    language: Language,
    notice: Option<PairingNotice>,
    open_available: bool,
) -> Option<&'static str> {
    match notice {
        Some(PairingNotice::CloseFailed) if open_available => {
            Some(main_window::pairing_not_closed(language))
        }
        Some(PairingNotice::TrackerChanged | PairingNotice::UnpairFailed) => {
            Some(common::unpair_failed(language))
        }
        _ => None,
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) enum RowControl {
    #[default]
    Hidden,
    Ready(PairingAction),
    Busy,
}

impl From<Option<PairingAction>> for RowControl {
    fn from(action: Option<PairingAction>) -> Self {
        action.map_or(Self::Hidden, Self::Ready)
    }
}

pub(super) fn tracker_control(tracker: &PairingTrackerView) -> RowControl {
    if tracker.pending {
        RowControl::Hidden
    } else if tracker.unpair == UnpairEntry::Busy {
        RowControl::Busy
    } else {
        tracker.unpair_action().into()
    }
}

pub(super) fn offline_control(entry: &PairingOfflineView) -> RowControl {
    if entry.unpair == UnpairEntry::Busy {
        RowControl::Busy
    } else {
        entry.unpair_action().into()
    }
}

pub(super) fn row_control(view: &PairingView, serial: Option<&Serial>) -> RowControl {
    if serial.is_some_and(|serial| view.row_unpair_busy(serial)) {
        RowControl::Busy
    } else {
        row_action(view, serial).into()
    }
}

pub(super) fn row_action(view: &PairingView, serial: Option<&Serial>) -> Option<PairingAction> {
    view.row_unpair_action(serial?)
}

/// Capacity can return without admission restarting; an expired notice is not required.
pub(super) fn admission_ended(view: &PairingView) -> bool {
    view.free > 0
        && !view.waiting
        && (matches!(view.state, PairingState::Open | PairingState::Full)
            || view.notice == Some(PairingNotice::OpenExpired))
}

/// Remembers appearance times only while this dialog is open.
#[derive(Default)]
pub(super) struct CardMotion {
    previous: Option<Vec<ConnId>>,
    started: Vec<(ConnId, f64)>,
}

impl CardMotion {
    pub(super) fn frame(&mut self, connections: &[ConnId], now: f64, enabled: bool) {
        self.started
            .retain(|(conn, start)| enabled && connections.contains(conn) && now - start < 0.25);
        if enabled && let Some(previous) = &self.previous {
            for &conn in connections {
                if !previous.contains(&conn) {
                    self.started.push((conn, now));
                }
            }
        }
        self.previous = Some(connections.to_vec());
    }

    pub(super) fn opacity(&self, conn: ConnId, now: f64) -> f32 {
        self.started
            .iter()
            .find(|(known, _)| *known == conn)
            .map_or(1.0, |(_, start)| {
                let progress = ((now - start) / 0.25).clamp(0.0, 1.0) as f32;
                1.0 - (1.0 - progress).powi(2)
            })
    }
}

#[cfg(test)]
mod tests {
    const JA: Language = Language::Ja;

    #[test]
    fn dialog_repeats_only_unpair_failures_with_the_approved_copy() {
        for notice in [PairingNotice::TrackerChanged, PairingNotice::UnpairFailed] {
            assert_eq!(
                dialog_notice_text(JA, Some(notice)),
                Some("ペアリングを解除できませんでした。もう一度押してください")
            );
            assert_eq!(
                dialog_notice_text(JA, Some(notice)),
                notice_text(JA, Some(notice), true)
            );
        }
        for notice in [
            None,
            Some(PairingNotice::OpenFailed),
            Some(PairingNotice::OpenExpired),
            Some(PairingNotice::CloseFailed),
            Some(PairingNotice::Unpaired),
        ] {
            assert_eq!(dialog_notice_text(JA, notice), None);
        }
    }

    #[test]
    fn close_failure_recovery_is_shown_only_while_pairing_can_be_opened() {
        let failed = Some(PairingNotice::CloseFailed);
        assert_eq!(notice_text(JA, failed, false), None);
        assert_eq!(
            notice_text(JA, failed, true),
            Some(
                "ペアリングを完了できませんでした。新規ペアリングを開いて、「これで完了です」を押してください"
            )
        );
        // A temporary block hides the instruction without consuming it.
        assert_eq!(notice_text(JA, failed, false), None);
        assert!(notice_text(JA, failed, true).is_some());
        assert_eq!(notice_text(JA, None, true), None);
        for notice in [PairingNotice::TrackerChanged, PairingNotice::UnpairFailed] {
            assert_eq!(
                notice_text(JA, Some(notice), false),
                notice_text(JA, Some(notice), true)
            );
        }
    }

    use openut_runtime::pairing::{Pairing, PairingConfig, PairingInput, UnpairEntry, UnpairKind};
    use openut_runtime::{ConnId, Slot};

    use super::*;

    fn opened_pairing(records: [openut_dongle::decode::SlotStatus; 5]) -> Pairing {
        use openut_runtime::SendOutcome;
        use openut_runtime::pairing::PairingOutput;

        let mut pairing = Pairing::new(PairingConfig::default());
        let output = pairing.apply(0, PairingInput::Action(PairingAction::Open), Ok(()));
        let [PairingOutput::Send(query)] = output.as_slice() else {
            panic!("expected the initial slot query");
        };
        let query = *query;
        pairing.apply(
            1,
            PairingInput::SendOutcome {
                send: query,
                outcome: SendOutcome::Sent,
            },
            Ok(()),
        );
        let output = pairing.apply(
            2,
            PairingInput::QueryReply {
                seq: query.seq,
                slots: records,
            },
            Ok(()),
        );
        for event in output {
            let PairingOutput::Send(send) = event else {
                panic!("opening does not unpair a tracker");
            };
            assert_eq!(send.id, openut_command::CommandId::Dc03a);
            pairing.apply(
                3,
                PairingInput::SendOutcome {
                    send,
                    outcome: SendOutcome::Sent,
                },
                Ok(()),
            );
        }
        pairing
    }

    fn registration(flags: u8) -> openut_dongle::decode::SlotStatus {
        openut_dongle::decode::SlotStatus {
            status: if flags & 2 == 0 { 3 } else { 8 },
            timeout_ms: 0,
            flags,
        }
    }

    #[test]
    fn refreshed_admission_flags_select_restart_guidance_without_an_expiry_notice() {
        let mut pairing = opened_pairing([registration(0); 5]);
        assert!(pairing.view().waiting);
        assert!(!admission_ended(&pairing.view()));
        let mut still_waiting = [registration(0); 5];
        still_waiting[4].flags = 4;
        assert!(
            pairing
                .apply(1_000, PairingInput::Slots(still_waiting), Ok(()))
                .is_empty()
        );
        assert!(pairing.view().waiting);
        assert!(!admission_ended(&pairing.view()));
        assert!(
            pairing
                .apply(1_001, PairingInput::Slots([registration(0); 5]), Ok(()))
                .is_empty()
        );
        let view = pairing.view();
        assert_eq!(
            (view.state, view.waiting, view.free, view.notice),
            (PairingState::Open, false, 5, None)
        );
        assert!(admission_ended(&view));
        assert!(
            pairing.advance_to(1_100, Ok(())).is_empty(),
            "guidance must not restart admission automatically"
        );
    }

    #[test]
    fn capacity_reclaimed_after_a_full_open_also_needs_an_explicit_reopen() {
        let mut pairing = opened_pairing([registration(2); 5]);
        assert_eq!(
            (pairing.view().state, pairing.view().free),
            (PairingState::Full, 0)
        );
        assert!(!admission_ended(&pairing.view()));
        assert!(
            pairing
                .apply(1_000, PairingInput::Slots([registration(0); 5]), Ok(()))
                .is_empty()
        );
        let view = pairing.view();
        assert_eq!(
            (view.state, view.waiting, view.free, view.notice),
            (PairingState::Full, false, 5, None)
        );
        assert!(admission_ended(&view));
    }

    #[test]
    fn initial_open_does_not_flash_ended_guidance_before_admission_is_ready() {
        let mut pairing = Pairing::new(PairingConfig::default());
        assert!(!admission_ended(&pairing.view()));
        pairing.apply(0, PairingInput::Action(PairingAction::Open), Ok(()));
        assert_eq!(pairing.view().state, PairingState::Opening);
        assert!(!admission_ended(&pairing.view()));
    }

    #[test]
    fn expired_admission_still_selects_restart_guidance_after_closing_starts() {
        let mut pairing = opened_pairing([registration(0); 5]);
        pairing.advance_to(600_003, Ok(()));
        let view = pairing.view();
        assert_eq!(
            (view.state, view.waiting, view.notice),
            (
                PairingState::Closing,
                false,
                Some(PairingNotice::OpenExpired)
            )
        );
        assert!(admission_ended(&view));
    }

    #[test]
    fn row_unpair_is_named_and_uses_the_rendered_identity_and_revision() {
        let mut pairing = Pairing::new(PairingConfig::default());
        let slot = Slot::new(2).unwrap();
        let conn = ConnId(1);
        pairing.apply(0, PairingInput::Connected { slot, conn }, Ok(()));
        assert_eq!(pairing.view().trackers[0].unpair, UnpairEntry::None);
        let serial = Serial("SYNTHETIC-A0001".to_owned());
        pairing.apply(
            1,
            PairingInput::Serial {
                slot,
                conn,
                serial: serial.clone(),
            },
            Ok(()),
        );
        let rendered = pairing.view();
        assert_eq!(rendered.trackers[0].unpair, UnpairEntry::Named);
        let expected = PairingAction::Unpair {
            slot,
            rev: rendered.trackers[0].rev,
            kind: UnpairKind::Named(serial.clone()),
        };
        assert_eq!(row_action(&rendered, Some(&serial)), Some(expected.clone()));
        assert_eq!(
            row_action(&rendered, Some(&Serial("SYNTHETIC-B0001".to_owned()))),
            None
        );
        pairing.apply(
            2,
            PairingInput::Connected {
                slot,
                conn: ConnId(2),
            },
            Ok(()),
        );
        assert_eq!(row_action(&pairing.view(), Some(&serial)), None);
        assert_eq!(row_action(&rendered, Some(&serial)), Some(expected));
    }

    #[test]
    fn row_control_follows_the_snapshot_through_busy_and_failed_unpairing() {
        use openut_runtime::SendOutcome;
        use openut_runtime::pairing::PairingOutput;

        let mut pairing = Pairing::new(PairingConfig::default());
        let slot = Slot::new(1).unwrap();
        let conn = ConnId(9);
        let serial = Serial("SYNTHAAAA0001".into());
        pairing.apply(0, PairingInput::Connected { slot, conn }, Ok(()));
        assert_eq!(
            row_control(&pairing.view(), Some(&serial)),
            RowControl::Hidden
        );
        pairing.apply(
            1,
            PairingInput::Serial {
                slot,
                conn,
                serial: serial.clone(),
            },
            Ok(()),
        );
        let ready = pairing.view();
        let action = row_action(&ready, Some(&serial)).unwrap();
        assert_eq!(
            row_control(&ready, Some(&serial)),
            RowControl::Ready(action.clone())
        );
        let output = pairing.apply(2, PairingInput::Action(action), Ok(()));
        let [PairingOutput::Send(send)] = output.as_slice() else {
            panic!("one unpair intent")
        };
        let busy = pairing.view();
        assert_eq!(row_control(&busy, Some(&serial)), RowControl::Busy);
        assert_eq!(tracker_control(&busy.trackers[0]), RowControl::Busy);
        let mut identifying = busy.trackers[0].clone();
        identifying.pending = true;
        assert_eq!(tracker_control(&identifying), RowControl::Hidden);
        assert_eq!(row_action(&busy, Some(&serial)), None);
        assert_eq!(row_control(&busy, None), RowControl::Hidden);
        assert_eq!(
            row_control(&busy, Some(&Serial("SYNTHBBBB0002".into()))),
            RowControl::Hidden
        );
        pairing.apply(
            3,
            PairingInput::SendOutcome {
                send: *send,
                outcome: SendOutcome::Failed,
            },
            Ok(()),
        );
        assert!(matches!(
            row_control(&pairing.view(), Some(&serial)),
            RowControl::Ready(_)
        ));
        // Reopening uses the same immutable snapshot; no UI-local pending flag exists.
        assert_eq!(row_control(&busy, Some(&serial)), RowControl::Busy);
    }

    #[test]
    fn offline_entry_control_keeps_busy_without_an_action_until_the_snapshot_changes() {
        use openut_runtime::SendOutcome;
        use openut_runtime::pairing::PairingOutput;

        let mut pairing = opened_pairing([registration(2); 5]);
        let view = pairing.view();
        assert_eq!(view.offline.len(), 5);
        let ready = &view.offline[0];
        let action = ready.unpair_action().unwrap();
        assert_eq!(offline_control(ready), RowControl::Ready(action.clone()));
        let output = pairing.apply(4, PairingInput::Action(action), Ok(()));
        let [PairingOutput::Send(send)] = output.as_slice() else {
            panic!("one unpair intent")
        };
        let busy = pairing.view();
        assert_eq!(offline_control(&busy.offline[0]), RowControl::Busy);
        assert_eq!(busy.offline[0].unpair_action(), None);
        assert!(matches!(
            offline_control(&busy.offline[1]),
            RowControl::Ready(_)
        ));
        pairing.apply(
            5,
            PairingInput::SendOutcome {
                send: *send,
                outcome: SendOutcome::Failed,
            },
            Ok(()),
        );
        assert!(matches!(
            offline_control(&pairing.view().offline[0]),
            RowControl::Ready(_)
        ));
        assert_eq!(offline_control(&busy.offline[0]), RowControl::Busy);
    }

    #[test]
    fn unnamed_slots_have_no_row_action() {
        let mut pairing = Pairing::new(PairingConfig::default());
        let slot = Slot::new(2).unwrap();
        let conn = ConnId(1);
        pairing.apply(0, PairingInput::Connected { slot, conn }, Ok(()));
        pairing.apply(1, PairingInput::IdentityComplete { slot, conn }, Ok(()));
        let view = pairing.view();
        assert_eq!(view.trackers[0].unpair, UnpairEntry::Unnamed);
        assert!(view.trackers[0].unpair_action().is_some());
        assert_eq!(row_action(&view, None), None);
        assert_eq!(
            row_action(&view, Some(&Serial("SYNTHETIC-0001".to_owned()))),
            None
        );
    }

    #[test]
    fn disconnected_named_rows_keep_the_guarded_action_while_the_dialog_hides_them() {
        let mut pairing = Pairing::new(PairingConfig::default());
        let slot = Slot::new(2).unwrap();
        let conn = ConnId(1);
        let serial = Serial("SYNTHAAAA0001".into());
        pairing.apply(0, PairingInput::Connected { slot, conn }, Ok(()));
        pairing.apply(
            1,
            PairingInput::Serial {
                slot,
                conn,
                serial: serial.clone(),
            },
            Ok(()),
        );
        let action = row_action(&pairing.view(), Some(&serial));
        pairing.apply(2, PairingInput::Disconnected { slot, conn }, Ok(()));
        let view = pairing.view();
        assert!(view.trackers.is_empty());
        assert!(view.offline.is_empty());
        assert_eq!(view.free, 4);
        assert_eq!(row_action(&view, Some(&serial)), action);
    }

    #[test]
    fn duplicate_serials_do_not_choose_an_arbitrary_slot_for_a_table_row() {
        let mut pairing = Pairing::new(PairingConfig::default());
        let serial = Serial("SYNTHAAAA0001".into());
        for index in [1, 3] {
            let slot = Slot::new(index).unwrap();
            let conn = ConnId(u64::from(index));
            pairing.apply(0, PairingInput::Connected { slot, conn }, Ok(()));
            pairing.apply(
                1,
                PairingInput::Serial {
                    slot,
                    conn,
                    serial: serial.clone(),
                },
                Ok(()),
            );
        }
        assert_eq!(row_action(&pairing.view(), Some(&serial)), None);
    }

    #[test]
    fn trial_disabled_does_not_project_even_a_known_slot_action() {
        use openut_runtime::pairing::PairingBlock;

        let mut pairing = Pairing::new(PairingConfig::default());
        let slot = Slot::new(2).unwrap();
        let conn = ConnId(1);
        let serial = Serial("SYNTHETIC-0001".to_owned());
        let disabled = Err(PairingBlock::FeatureUnavailable);
        pairing.apply(0, PairingInput::Connected { slot, conn }, disabled);
        pairing.apply(
            1,
            PairingInput::Serial {
                slot,
                conn,
                serial: serial.clone(),
            },
            disabled,
        );
        let view = pairing.view();
        assert_eq!(view.trackers[0].unpair, UnpairEntry::None);
        assert_eq!(row_action(&view, Some(&serial)), None);
    }

    #[test]
    fn scope_rejection_preserves_observed_row_metadata_for_another_explicit_attempt() {
        use openut_runtime::pairing::PairingBlock;
        let mut pairing = Pairing::new(PairingConfig::default());
        let slot = Slot::new(2).unwrap();
        let conn = ConnId(1);
        let serial = Serial("SYNTHETIC-0001".to_owned());
        pairing.apply(0, PairingInput::Connected { slot, conn }, Ok(()));
        pairing.apply(
            1,
            PairingInput::Serial {
                slot,
                conn,
                serial: serial.clone(),
            },
            Ok(()),
        );
        let shown = row_action(&pairing.view(), Some(&serial)).expect("observed named row");
        pairing.reject_action(PairingBlock::FeatureUnavailable);
        assert_eq!(
            pairing.view().blocked,
            Some(PairingBlock::FeatureUnavailable)
        );
        assert_eq!(row_action(&pairing.view(), Some(&serial)), Some(shown));
    }
}

#[cfg(test)]
mod motion_tests {
    use super::*;

    #[test]
    fn initial_cards_are_visible_and_new_connections_fade_at_the_right_edge() {
        let mut motion = CardMotion::default();
        motion.frame(&[ConnId(3), ConnId(1)], 2.0, true);
        assert_eq!(motion.opacity(ConnId(3), 2.0), 1.0);
        assert_eq!(motion.opacity(ConnId(1), 2.0), 1.0);
        motion.frame(&[ConnId(3), ConnId(1), ConnId(4)], 3.0, true);
        assert_eq!(motion.opacity(ConnId(4), 3.0), 0.0);
        assert_eq!(motion.opacity(ConnId(4), 3.125), 0.75);
        assert_eq!(motion.opacity(ConnId(3), 3.0), 1.0);
        motion.frame(&[ConnId(3), ConnId(1), ConnId(4)], 3.25, true);
        assert_eq!(motion.opacity(ConnId(4), 3.25), 1.0);
    }

    #[test]
    fn identity_updates_and_compaction_do_not_restart_a_fade() {
        let mut motion = CardMotion::default();
        motion.frame(&[ConnId(1), ConnId(2), ConnId(3)], 0.0, true);
        motion.frame(&[ConnId(1), ConnId(2), ConnId(3)], 1.0, true);
        assert_eq!(motion.opacity(ConnId(2), 1.0), 1.0);
        motion.frame(&[ConnId(1), ConnId(3)], 2.0, true);
        assert_eq!(motion.opacity(ConnId(3), 2.0), 1.0);
        motion.frame(&[ConnId(1), ConnId(3), ConnId(4)], 3.0, true);
        assert_eq!(motion.opacity(ConnId(4), 3.0), 0.0);
    }

    #[test]
    fn disabled_motion_and_reopening_start_with_fully_visible_cards() {
        let mut motion = CardMotion::default();
        motion.frame(&[], 0.0, true);
        motion.frame(&[ConnId(1)], 1.0, true);
        motion.frame(&[ConnId(1), ConnId(2)], 1.1, false);
        assert_eq!(motion.opacity(ConnId(1), 1.1), 1.0);
        assert_eq!(motion.opacity(ConnId(2), 1.1), 1.0);
        motion = CardMotion::default();
        motion.frame(&[ConnId(1), ConnId(2)], 2.0, true);
        assert_eq!(motion.opacity(ConnId(1), 2.0), 1.0);
    }
}
