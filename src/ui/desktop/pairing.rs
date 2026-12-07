//! Pairing dialogs shared by every trial scope.

use super::render::pairing;
use eframe::egui;
use openut_runtime::pairing::{PairingAction, PairingBlock, PairingNotice, PairingView};

#[derive(Clone, Copy, Eq, PartialEq)]
enum Request {
    Open,
    Close,
    Unpair,
}

#[derive(Default)]
pub(super) struct Dialogs {
    admission: bool,
    focus_admission: bool,
    reason: Option<pairing::Problem>,
    focus_reason: bool,
    block: Option<PairingBlock>,
    notice: Option<PairingNotice>,
    pending: Option<Request>,
    motion: crate::ui::pairing::CardMotion,
}

impl Dialogs {
    pub(super) fn open_reply(&mut self, reply: Result<bool, PairingBlock>) -> bool {
        match reply {
            Ok(false) => return false,
            Ok(true) => {
                self.motion = Default::default();
                self.admission = true;
                self.focus_admission = true;
                self.reason = None;
            }
            Err(reason) => {
                self.admission = false;
                self.reason = Some(pairing::Problem::Blocked(reason));
                self.focus_reason = true;
            }
        }
        self.pending = None;
        true
    }

    pub(super) fn visible(&self) -> bool {
        self.admission || self.reason.is_some()
    }

    pub(super) fn close(&mut self) {
        *self = Self::default();
    }

    pub(super) fn dismiss_reason(&mut self) {
        self.reason = None;
        self.focus_reason = false;
    }

    pub(super) fn draw_behind_exit(
        &mut self,
        ui: &mut egui::Ui,
        view: Option<&PairingView>,
        serial_tail_length: usize,
    ) {
        if self.admission
            && let Some(view) = view
        {
            // Keep admission visible without consuming Escape or changing its focus state.
            let _ = pairing::admission(ui, view, serial_tail_length, &mut self.motion, false, true);
        }
    }

    pub(super) fn request(&mut self, action: &PairingAction) {
        self.pending = Some(match action {
            PairingAction::Open => {
                self.motion = Default::default();
                self.admission = true;
                self.focus_admission = true;
                Request::Open
            }
            PairingAction::Close => {
                self.admission = false;
                Request::Close
            }
            PairingAction::Unpair { .. } => Request::Unpair,
        });
    }

    pub(super) fn observe(&mut self, view: &PairingView) -> bool {
        let pending = self.pending.take();
        let changed = if let Some(block) = view.blocked
            && (pending.is_some() || self.block != Some(block))
            && (pending.is_some() || self.admission)
        {
            if pending != Some(Request::Unpair)
                || matches!(
                    block,
                    PairingBlock::HubAppeared
                        | PairingBlock::CaptureOverflow
                        | PairingBlock::DongleStopped
                )
            {
                self.admission = false;
            }
            self.reason = Some(pairing::Problem::Blocked(block));
            true
        } else if view.notice == Some(PairingNotice::OpenFailed)
            && (pending == Some(Request::Open) || self.notice != view.notice)
            && self.admission
        {
            self.admission = false;
            self.reason = Some(pairing::Problem::OpenFailed);
            true
        } else {
            false
        };
        self.block = view.blocked;
        self.notice = view.notice;
        self.focus_reason |= changed;
        changed
    }

    pub(super) fn draw(
        &mut self,
        ui: &mut egui::Ui,
        view: Option<&PairingView>,
        serial_tail_length: usize,
    ) -> Option<PairingAction> {
        let overlay = self.reason.is_some();
        let admission = if self.admission
            && let Some(view) = view
        {
            let focus = !overlay && std::mem::take(&mut self.focus_admission);
            pairing::admission(
                ui,
                view,
                serial_tail_length,
                &mut self.motion,
                focus,
                overlay,
            )
        } else {
            None
        };
        if let Some(reason) = self.reason {
            if pairing::reason(ui, reason, std::mem::take(&mut self.focus_reason)) {
                self.reason = None;
                self.focus_admission = self.admission;
                ui.ctx().request_repaint();
            }
            return None;
        }
        admission
    }
}

pub(super) fn notice_text(notice: Option<PairingNotice>) -> Option<&'static str> {
    match notice {
        Some(PairingNotice::CloseFailed) => Some("ペアリングの受付を終了できませんでした"),
        Some(PairingNotice::TrackerChanged) => {
            Some("ペアリングを解除できませんでした。もう一度押してください")
        }
        Some(PairingNotice::UnpairFailed) => {
            Some("ペアリングを解除できませんでした。もう一度押してください")
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use openut_runtime::pairing::{Pairing, PairingConfig, PairingState, UnpairKind};
    use openut_runtime::{Slot, SlotRev};

    use super::*;

    #[test]
    fn exit_dismisses_the_reason_without_closing_admission() {
        let mut dialogs = Dialogs {
            admission: true,
            reason: Some(pairing::Problem::Blocked(PairingBlock::FeatureUnavailable)),
            focus_reason: true,
            ..Default::default()
        };
        dialogs.dismiss_reason();
        assert!(dialogs.admission && dialogs.visible());
        assert!(dialogs.reason.is_none() && !dialogs.focus_reason);
    }

    #[test]
    fn ignored_open_does_not_reopen_a_closing_dialog_or_erase_an_allowed_reply() {
        let mut dialogs = Dialogs::default();
        assert!(dialogs.open_reply(Ok(true)));
        assert!(dialogs.visible());
        assert!(!dialogs.open_reply(Ok(false)));
        assert!(dialogs.visible());
        dialogs.request(&PairingAction::Close);
        assert!(!dialogs.visible());
        assert!(!dialogs.open_reply(Ok(false)));
        assert!(!dialogs.visible());
    }

    #[test]
    fn open_reply_uses_the_actual_decision_without_replaying_a_stale_blocked_snapshot() {
        let mut view = Pairing::new(PairingConfig::default()).view();
        view.blocked = Some(PairingBlock::FeatureUnavailable);
        let mut dialogs = Dialogs::default();
        assert!(!dialogs.observe(&view));
        assert!(dialogs.open_reply(Ok(true)));
        assert!(!dialogs.observe(&view));
        assert!(dialogs.admission && dialogs.reason.is_none());
        assert!(dialogs.open_reply(Err(PairingBlock::CaptureOverflow)));
        assert!(!dialogs.admission);
        assert!(matches!(
            dialogs.reason,
            Some(pairing::Problem::Blocked(PairingBlock::CaptureOverflow))
        ));
    }

    #[test]
    fn a_blocked_open_shows_the_reason_only_after_the_user_acts() {
        let mut view = Pairing::new(PairingConfig::default()).view();
        view.blocked = Some(PairingBlock::DongleMissing);
        let mut dialogs = Dialogs::default();
        assert!(!dialogs.observe(&view));
        assert!(dialogs.reason.is_none());

        dialogs.request(&PairingAction::Open);
        assert!(dialogs.observe(&view));
        assert!(!dialogs.admission);
        assert!(matches!(
            dialogs.reason,
            Some(pairing::Problem::Blocked(PairingBlock::DongleMissing))
        ));
    }

    #[test]
    fn an_unpair_reason_overlays_admission_but_ownership_loss_closes_it() {
        let mut view = Pairing::new(PairingConfig::default()).view();
        view.state = PairingState::Open;
        let mut dialogs = Dialogs::default();
        dialogs.request(&PairingAction::Open);
        assert!(!dialogs.observe(&view));
        dialogs.request(&PairingAction::Unpair {
            slot: Slot::new(2).unwrap(),
            rev: SlotRev(5),
            kind: UnpairKind::Unnamed,
        });
        view.blocked = Some(PairingBlock::HubRunning);
        assert!(dialogs.observe(&view));
        assert!(dialogs.admission);
        assert!(dialogs.reason.is_some());

        view.blocked = Some(PairingBlock::DongleMissing);
        view.state = PairingState::Stopped;
        assert!(dialogs.observe(&view));
        assert!(!dialogs.admission);
        assert!(matches!(
            dialogs.reason,
            Some(pairing::Problem::Blocked(PairingBlock::DongleMissing))
        ));
    }

    #[test]
    fn expiration_keeps_the_dialog_open_until_the_user_dismisses_it() {
        let mut view = Pairing::new(PairingConfig::default()).view();
        let mut dialogs = Dialogs::default();
        dialogs.request(&PairingAction::Open);
        view.notice = Some(PairingNotice::OpenExpired);
        assert!(!dialogs.observe(&view));
        assert!(dialogs.admission);
        dialogs.request(&PairingAction::Close);
        assert!(!dialogs.admission);
    }

    #[test]
    fn a_latched_stop_closes_admission_even_when_an_unpair_request_is_pending() {
        for block in [
            PairingBlock::CaptureOverflow,
            PairingBlock::HubAppeared,
            PairingBlock::DongleStopped,
        ] {
            let mut view = Pairing::new(PairingConfig::default()).view();
            view.state = PairingState::Open;
            let mut dialogs = Dialogs::default();
            dialogs.request(&PairingAction::Open);
            assert!(!dialogs.observe(&view));
            dialogs.request(&PairingAction::Unpair {
                slot: Slot::new(2).unwrap(),
                rev: SlotRev(5),
                kind: UnpairKind::Unnamed,
            });
            view.state = PairingState::Stopped;
            view.blocked = Some(block);
            assert!(dialogs.observe(&view));
            assert!(!dialogs.admission);
            assert!(
                matches!(dialogs.reason, Some(pairing::Problem::Blocked(reason)) if reason == block)
            );
        }
    }
}
