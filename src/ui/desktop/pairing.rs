//! Run the normal desktop shell around the explicitly requested K5 trial.

use std::cell::RefCell;
use std::rc::Rc;

use eframe::egui;
use openut::run::RunOptions;
use openut::run::pairing_io::{PairingSnapshot, PairingUiSession};
use openut_core::display::DisplayModel;
use openut_runtime::pairing::{
    PairingAction, PairingBlock, PairingNotice, PairingState, PairingView,
};

use super::render::{self, PairingControls, pairing};
use super::settings::SettingsWindow;
use super::shell;
use crate::ui::{pairing::row_action, view};

const TRACKING_WAIT_S: u64 = 60;

pub(in crate::ui) fn run(options: RunOptions) -> Result<(), String> {
    // Keep the console available for progress, --record and Ctrl+C.
    let settings_path = options.config_path.clone();
    let session = Rc::new(PairingUiSession::spawn(options)?);
    let settings = SettingsWindow::new(settings_path.as_deref(), session.frequency());
    let window_session = Rc::clone(&session);
    let refresh_session = Rc::clone(&session);
    let finished_session = Rc::clone(&session);
    let window = Rc::new(RefCell::new(Window {
        settings: Some(settings),
        ..Window::default()
    }));
    let refresh_window = Rc::clone(&window);
    let result = shell::run_until(
        "OpenUT",
        egui::ViewportBuilder::default()
            .with_inner_size([1120.0, 640.0])
            .with_min_inner_size([1000.0, 600.0]),
        move |ui, openings| {
            let mut window = window.borrow_mut();
            if let Some(settings) = &mut window.settings {
                settings.observe_openings(openings);
            }
            window.draw(ui, &window_session);
        },
        Some(Box::new(move || {
            refresh_window
                .borrow_mut()
                .refresh(refresh_session.snapshot())
        })),
        Some(Box::new(move || finished_session.finished())),
    );
    let session = Rc::try_unwrap(session)
        .map_err(|_| "ペアリングの処理を終了できませんでした。".to_owned())?;
    let user_quit = matches!(result, Ok(shell::End::UserQuit));
    let outcome = session.finish(user_quit);
    result.map(|_| ()).and(outcome)
}

struct Window {
    settings: Option<SettingsWindow>,
    snapshot: Option<PairingSnapshot>,
    waiting: DisplayModel,
    first_refresh: bool,
    dialog: Dialogs,
    error: Option<String>,
}

impl Default for Window {
    fn default() -> Self {
        Self {
            settings: None,
            snapshot: None,
            waiting: view::waiting(),
            first_refresh: true,
            dialog: Dialogs::default(),
            error: None,
        }
    }
}

impl Window {
    fn refresh(&mut self, next: Option<PairingSnapshot>) -> Option<shell::Refresh> {
        let open_window = std::mem::take(&mut self.first_refresh);
        let changed = next.is_some_and(|next| {
            let changed = self.snapshot.as_ref().is_none_or(|previous| {
                previous.display != next.display || previous.pairing != next.pairing
            });
            self.snapshot = Some(next);
            changed
        });
        let settings_changed = self
            .settings
            .as_mut()
            .is_some_and(SettingsWindow::poll_changed);
        let dialogs_changed = self
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| self.dialog.observe(&snapshot.pairing));
        if !(open_window || changed || dialogs_changed || settings_changed) {
            return None;
        }
        let tray = view::tray(self.display(), TRACKING_WAIT_S);
        Some(shell::Refresh {
            overall: tray.overall,
            tooltip: tray.tooltip,
            open_window,
        })
    }

    fn display(&self) -> &DisplayModel {
        self.snapshot
            .as_ref()
            .map_or(&self.waiting, |snapshot| &snapshot.display)
    }

    fn draw(&mut self, ui: &mut egui::Ui, session: &PairingUiSession) {
        if self
            .settings
            .as_mut()
            .is_some_and(|settings| settings.draw_if_open(ui))
        {
            return;
        }
        let display = self.display();
        let pairing = self.snapshot.as_ref().map(|snapshot| &snapshot.pairing);
        let view = view::window(display, TRACKING_WAIT_S);
        let actions = display
            .devices
            .iter()
            .map(|row| pairing.and_then(|shown| row_action(shown, row.serial.as_ref())))
            .collect::<Vec<_>>();
        let action = render::draw(
            ui,
            &view,
            self.error.as_deref(),
            pairing.and_then(|shown| notice_text(shown.notice)),
            Some(PairingControls {
                open_available: pairing.is_some_and(|shown| {
                    matches!(shown.state, PairingState::Closed | PairingState::Stopped)
                }),
                unpair_actions: &actions,
            }),
            false,
            None,
        );
        if matches!(action, Some(render::Action::Settings))
            && !self.dialog.admission
            && self.dialog.reason.is_none()
        {
            if let Some(settings) = &mut self.settings {
                settings.open();
            }
            ui.ctx().request_repaint();
            return;
        }
        let action = if self.dialog.admission || self.dialog.reason.is_some() {
            self.dialog.draw(ui, pairing)
        } else if let Some(render::Action::Pairing(action)) = action {
            Some(action)
        } else {
            None
        };
        if let Some(action) = action {
            match session.action(action.clone()) {
                Ok(()) => {
                    self.dialog.request(&action);
                    self.error = None;
                }
                Err(error) => self.error = Some(error),
            }
            ui.ctx().request_repaint();
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Request {
    Open,
    Close,
    Unpair,
}

#[derive(Default)]
struct Dialogs {
    admission: bool,
    focus_admission: bool,
    reason: Option<pairing::Problem>,
    focus_reason: bool,
    block: Option<PairingBlock>,
    notice: Option<PairingNotice>,
    pending: Option<Request>,
}

impl Dialogs {
    fn request(&mut self, action: &PairingAction) {
        self.pending = Some(match action {
            PairingAction::Open => {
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

    fn observe(&mut self, view: &PairingView) -> bool {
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

    fn draw(&mut self, ui: &mut egui::Ui, view: Option<&PairingView>) -> Option<PairingAction> {
        let overlay = self.reason.is_some();
        let admission = if self.admission
            && let Some(view) = view
        {
            let focus = !overlay && std::mem::take(&mut self.focus_admission);
            pairing::admission(ui, view, focus, overlay)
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

fn notice_text(notice: Option<PairingNotice>) -> Option<&'static str> {
    match notice {
        Some(PairingNotice::CloseFailed) => Some("ペアリングの受け付けを停止できませんでした"),
        Some(PairingNotice::TrackerChanged) => Some("トラッカーが変わったかもしれません"),
        Some(PairingNotice::UnpairFailed) => Some("ペアリングを解除できませんでした"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use openut_runtime::pairing::{Pairing, PairingConfig, UnpairKind};
    use openut_runtime::{Slot, SlotRev};

    use super::*;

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
