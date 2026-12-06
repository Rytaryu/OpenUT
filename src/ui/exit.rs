//! Desktop exit decisions, independent of the native window and runtime worker.

pub(super) use openut::early_error::DesktopEnd as End;

pub(super) struct ShellOutcome {
    pub(super) result: Result<End, String>,
    pub(super) state: openut::early_error::DesktopState,
}

/// Preserve the lifetime/exit observations even when native teardown fails.
pub(super) fn capture_shell(
    run: impl FnOnce(&mut openut::early_error::DesktopState) -> Result<End, String>,
) -> ShellOutcome {
    let mut state = openut::early_error::DesktopState::default();
    let result = run(&mut state);
    ShellOutcome { result, state }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Request {
    Quit,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum Response {
    #[default]
    None,
    Show,
    Hide,
    Minimize,
    End(End),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum WindowVisibility {
    #[default]
    Visible,
    Hidden,
    Minimized,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum QuitOrigin {
    Window,
    Tray,
}

impl QuitOrigin {
    pub(super) fn visibility(self, visible: bool, minimized: Option<bool>) -> WindowVisibility {
        match (self, visible, minimized) {
            (Self::Tray, false, _) => WindowVisibility::Hidden,
            (Self::Tray, true, Some(true)) => WindowVisibility::Minimized,
            _ => WindowVisibility::Visible,
        }
    }
}

pub(super) struct TrialState {
    pub(super) quit_enabled: bool,
    pub(super) response: Response,
    pub(super) end_choice: Option<End>,
}

pub(super) fn watcher_request(_request: Request) -> Response {
    Response::End(End::UserQuit)
}

pub(super) use trial::*;

mod trial {
    use super::*;

    #[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
    pub(in crate::ui) enum Phase {
        #[default]
        Idle,
        Choosing {
            power_off: bool,
        },
        Powering,
        Failed,
        Ending,
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub(in crate::ui) enum Action {
        Cancel,
        Restart,
        PowerOff,
        Finish,
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub(in crate::ui) enum ActionEffect {
        None,
        Restart,
        PowerOff,
    }

    #[derive(Default)]
    pub(in crate::ui) struct DialogState {
        pub(in crate::ui) phase: Phase,
        restore_visibility: WindowVisibility,
        pending: Response,
    }

    impl DialogState {
        pub(in crate::ui) fn visible(&self) -> bool {
            self.phase != Phase::Idle
        }

        pub(in crate::ui) fn request(
            &mut self,
            _request: Request,
            visibility: WindowVisibility,
            can_power_off: bool,
        ) -> Response {
            match self.phase {
                Phase::Idle => {
                    // A new request supersedes an unconsumed cancellation restoration.
                    self.pending = Response::None;
                    self.phase = Phase::Choosing {
                        power_off: can_power_off,
                    };
                    self.restore_visibility = visibility;
                    Response::Show
                }
                Phase::Failed => {
                    self.phase = Phase::Ending;
                    // A pending request to reveal the failed dialog must not survive exit.
                    self.pending = Response::None;
                    Response::End(End::UserQuit)
                }
                Phase::Choosing { .. } | Phase::Powering | Phase::Ending => Response::None,
            }
        }

        pub(in crate::ui) fn action(&mut self, action: Action) -> ActionEffect {
            match (self.phase, action) {
                (Phase::Choosing { .. }, Action::Cancel) => {
                    self.phase = Phase::Idle;
                    self.pending = match std::mem::take(&mut self.restore_visibility) {
                        WindowVisibility::Visible => Response::None,
                        WindowVisibility::Hidden => Response::Hide,
                        WindowVisibility::Minimized => Response::Minimize,
                    };
                }
                (Phase::Choosing { .. }, Action::Restart) => {
                    self.end(End::Restart);
                    return ActionEffect::Restart;
                }
                (Phase::Choosing { power_off: true }, Action::PowerOff) => {
                    self.phase = Phase::Powering;
                    return ActionEffect::PowerOff;
                }
                (Phase::Choosing { power_off: false } | Phase::Failed, Action::Finish) => {
                    self.end(End::UserQuit);
                }
                _ => {}
            }
            ActionEffect::None
        }

        pub(in crate::ui) fn rejected(&mut self) {
            if self.phase == Phase::Powering {
                self.phase = Phase::Choosing { power_off: true };
            }
        }

        pub(in crate::ui) fn power_complete(&mut self) -> bool {
            if self.phase != Phase::Powering {
                return false;
            }
            self.end(End::UserQuit);
            true
        }

        pub(in crate::ui) fn power_failed(&mut self) -> bool {
            if self.phase != Phase::Powering {
                return false;
            }
            self.phase = Phase::Failed;
            self.pending = Response::Show;
            true
        }

        fn end(&mut self, end: End) {
            self.phase = Phase::Ending;
            self.pending = Response::End(end);
        }

        pub(in crate::ui) fn update_ready(&mut self) {
            self.end(End::Update);
        }

        pub(in crate::ui) fn state(&mut self) -> TrialState {
            TrialState {
                quit_enabled: !matches!(self.phase, Phase::Powering | Phase::Ending),
                end_choice: match (self.phase, self.pending) {
                    (Phase::Powering | Phase::Failed, _) => Some(End::UserQuit),
                    (_, Response::End(end)) => Some(end),
                    _ => None,
                },
                response: std::mem::take(&mut self.pending),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_failures_preserve_window_lifetime_and_current_exit_choice() {
        use crate::ui::probe_state::ProbeState;
        use openut::early_error::{Context, Scene, message};

        for opened in [false, true] {
            for end in [
                End::RuntimeFinished,
                End::UserQuit,
                End::Restart,
                End::Update,
            ] {
                let outcome = capture_shell(|state| {
                    let mut window = ProbeState::default();
                    if opened {
                        window.open();
                        window.hide();
                        assert!(!window.visible());
                    }
                    state.window_opened = window.openings > 0;
                    state.end = end;
                    // This error stands for the native close barrier, after the UI ends.
                    Err("ウィンドウを閉じられませんでした。".to_owned())
                });
                assert!(outcome.result.is_err());
                assert_eq!(outcome.state.window_opened, opened);
                assert_eq!(outcome.state.end, end);
                let context = Context {
                    scene: Scene::Desktop,
                    autostart: true,
                    desktop: outcome.state,
                    restarted: false,
                    updated: false,
                };
                assert_eq!(
                    message(context, outcome.result.as_ref().unwrap_err()).is_some(),
                    opened && end == End::RuntimeFinished
                );
            }
        }
    }

    #[test]
    fn power_exit_choice_survives_a_runtime_stop_but_rejection_and_cancel_clear_it() {
        let mut dialog = DialogState::default();
        dialog.request(Request::Quit, WindowVisibility::Visible, true);
        assert_eq!(dialog.state().end_choice, None);
        dialog.action(Action::PowerOff);
        assert_eq!(dialog.state().end_choice, Some(End::UserQuit));
        let outcome = capture_shell(|state| {
            state.window_opened = true;
            // The worker stops before a final End response or native teardown completes.
            state.end = dialog.state().end_choice.unwrap_or(End::RuntimeFinished);
            Err("処理が途中で終了しました。".to_owned())
        });
        assert_eq!(outcome.state.end, End::UserQuit);
        dialog.power_failed();
        assert_eq!(dialog.state().end_choice, Some(End::UserQuit));

        let mut dialog = DialogState::default();
        dialog.request(Request::Quit, WindowVisibility::Visible, true);
        dialog.action(Action::PowerOff);
        dialog.rejected();
        assert_eq!(dialog.state().end_choice, None);
        dialog.action(Action::Cancel);
        assert_eq!(dialog.state().end_choice, None);
        assert!(!dialog.visible());
    }

    #[test]
    fn only_tray_quit_restores_hidden_or_current_native_minimization() {
        for (visible, minimized, tray_cancel) in [
            (false, None, WindowVisibility::Hidden),
            (false, Some(false), WindowVisibility::Hidden),
            (false, Some(true), WindowVisibility::Hidden),
            (true, None, WindowVisibility::Visible),
            (true, Some(false), WindowVisibility::Visible),
            (true, Some(true), WindowVisibility::Minimized),
        ] {
            assert_eq!(QuitOrigin::Tray.visibility(visible, minimized), tray_cancel);
            assert_eq!(
                QuitOrigin::Window.visibility(visible, minimized),
                WindowVisibility::Visible
            );
        }
    }

    #[test]
    fn watcher_close_uses_the_user_quit_cleanup_path() {
        assert_eq!(watcher_request(Request::Quit), Response::End(End::UserQuit));
    }

    mod trial {
        use super::*;

        #[test]
        fn replay_cancel_preserves_each_quit_origin_before_revealing_the_dialog() {
            for power_off in [false, true] {
                let mut dialog = DialogState::default();
                // The taskbar and Windows shortcuts can minimize without an app command.
                for (origin, visible, native_minimized, expected) in [
                    (QuitOrigin::Tray, true, Some(true), Response::Minimize),
                    (QuitOrigin::Tray, true, Some(false), Response::None),
                    (QuitOrigin::Tray, false, None, Response::Hide),
                    (QuitOrigin::Window, true, Some(true), Response::None),
                ] {
                    let prior = origin.visibility(visible, native_minimized);
                    assert_eq!(
                        dialog.request(Request::Quit, prior, power_off),
                        Response::Show
                    );
                    // Opening restores the native window; a later close must not replace prior.
                    assert_eq!(
                        dialog.request(
                            Request::Quit,
                            QuitOrigin::Window.visibility(true, Some(false)),
                            !power_off,
                        ),
                        Response::None
                    );
                    dialog.action(Action::Cancel);
                    assert_eq!(dialog.state().response, expected);
                    assert_eq!(dialog.state().response, Response::None);
                }
            }
        }

        #[test]
        fn both_dialogs_ignore_repeated_close_requests_and_preserve_their_choices() {
            for power_off in [false, true] {
                let mut dialog = DialogState::default();
                assert_eq!(
                    dialog.request(Request::Quit, WindowVisibility::Visible, power_off),
                    Response::Show
                );
                for eligibility in [true, false, true] {
                    assert_eq!(
                        dialog.request(Request::Quit, WindowVisibility::Hidden, eligibility),
                        Response::None
                    );
                    assert_eq!(dialog.phase, Phase::Choosing { power_off });
                }
                assert_eq!(dialog.action(Action::Cancel), ActionEffect::None);
                assert_eq!(dialog.state().response, Response::None);
                assert!(!dialog.visible());
            }
        }

        #[test]
        fn only_cancel_restores_the_window_state_from_before_the_dialog() {
            for (visibility, response) in [
                (WindowVisibility::Visible, Response::None),
                (WindowVisibility::Hidden, Response::Hide),
                (WindowVisibility::Minimized, Response::Minimize),
            ] {
                for eligible in [true, false] {
                    let mut dialog = DialogState::default();
                    dialog.request(Request::Quit, visibility, eligible);
                    dialog.request(Request::Quit, WindowVisibility::Visible, eligible);
                    dialog.action(Action::Cancel);
                    assert_eq!(dialog.state().response, response);
                    assert_eq!(dialog.state().response, Response::None);
                }
            }
        }

        #[test]
        fn a_new_close_supersedes_pending_cancel_restoration() {
            for visibility in [WindowVisibility::Hidden, WindowVisibility::Minimized] {
                let mut dialog = DialogState::default();
                dialog.request(Request::Quit, visibility, false);
                dialog.action(Action::Cancel);
                assert_eq!(
                    dialog.request(Request::Quit, WindowVisibility::Visible, true),
                    Response::Show
                );
                assert_eq!(dialog.state().response, Response::None);
                assert_eq!(dialog.phase, Phase::Choosing { power_off: true });
            }
        }

        #[test]
        fn simple_finish_does_not_turn_into_power_off_after_eligibility_changes() {
            let mut dialog = DialogState::default();
            dialog.request(Request::Quit, WindowVisibility::Visible, false);
            dialog.request(Request::Quit, WindowVisibility::Visible, true);
            assert_eq!(dialog.action(Action::PowerOff), ActionEffect::None);
            assert_eq!(dialog.phase, Phase::Choosing { power_off: false });
            assert_eq!(dialog.action(Action::Finish), ActionEffect::None);
            assert_eq!(dialog.state().response, Response::End(End::UserQuit));
            assert_eq!(dialog.state().response, Response::None);
            assert_eq!(dialog.action(Action::Restart), ActionEffect::None);
        }

        #[test]
        fn power_choice_still_delegates_to_runtime_revalidation_after_eligibility_changes() {
            let mut dialog = DialogState::default();
            dialog.request(Request::Quit, WindowVisibility::Visible, true);
            dialog.request(Request::Quit, WindowVisibility::Visible, false);
            assert_eq!(dialog.action(Action::Finish), ActionEffect::None);
            assert_eq!(dialog.action(Action::PowerOff), ActionEffect::PowerOff);
            assert_eq!(dialog.action(Action::PowerOff), ActionEffect::None);
            assert_eq!(dialog.action(Action::Cancel), ActionEffect::None);
            assert_eq!(dialog.action(Action::Restart), ActionEffect::None);
            assert_eq!(
                dialog.request(Request::Quit, WindowVisibility::Visible, true),
                Response::None
            );
            assert!(!dialog.state().quit_enabled);
        }

        #[test]
        fn restart_is_available_in_both_choices_and_is_accepted_only_once() {
            // The false case includes stopped sending, K5 scope, and a missing dongle.
            for eligible in [false, true] {
                let mut dialog = DialogState::default();
                dialog.request(Request::Quit, WindowVisibility::Visible, eligible);
                assert_eq!(dialog.action(Action::Restart), ActionEffect::Restart);
                assert_eq!(dialog.action(Action::Restart), ActionEffect::None);
                assert_eq!(dialog.state().response, Response::End(End::Restart));
                assert_eq!(dialog.state().response, Response::None);
            }
        }

        #[test]
        fn ready_update_uses_its_own_end_and_blocks_later_quit_or_power_requests() {
            for prior_visibility in [WindowVisibility::Visible, WindowVisibility::Hidden] {
                let mut dialog = DialogState::default();
                dialog.request(Request::Quit, prior_visibility, true);
                dialog.action(Action::Cancel);
                // An old cancellation must not hide the desktop instead of ending it.
                dialog.update_ready();
                assert_eq!(dialog.phase, Phase::Ending);
                assert_eq!(dialog.action(Action::PowerOff), ActionEffect::None);
                assert_eq!(dialog.action(Action::Restart), ActionEffect::None);
                assert_eq!(
                    dialog.request(Request::Quit, prior_visibility, true),
                    Response::None
                );
                let state = dialog.state();
                assert!(!state.quit_enabled);
                assert_eq!(state.response, Response::End(End::Update));
                let consumed = dialog.state();
                assert!(!consumed.quit_enabled);
                assert_eq!(consumed.response, Response::None);
            }
        }

        #[test]
        fn replay_power_completion_or_failure_produces_one_terminal_decision() {
            for failed in [false, true] {
                let mut dialog = DialogState::default();
                dialog.request(Request::Quit, WindowVisibility::Hidden, true);
                dialog.action(Action::PowerOff);
                for tick in 0..4 {
                    let changed = if failed {
                        dialog.power_failed()
                    } else {
                        dialog.power_complete()
                    };
                    assert_eq!(changed, tick == 0);
                    assert_eq!(
                        dialog.state().response,
                        match (failed, tick) {
                            (true, 0) => Response::Show,
                            (false, 0) => Response::End(End::UserQuit),
                            _ => Response::None,
                        }
                    );
                }
                assert_eq!(dialog.action(Action::Restart), ActionEffect::None);
                assert_eq!(
                    dialog.request(Request::Quit, WindowVisibility::Visible, false),
                    if failed {
                        Response::End(End::UserQuit)
                    } else {
                        Response::None
                    }
                );
                assert_eq!(
                    dialog.request(Request::Quit, WindowVisibility::Visible, true),
                    Response::None
                );
            }
        }

        #[test]
        fn rejected_power_request_keeps_the_original_power_choice() {
            let mut dialog = DialogState::default();
            dialog.request(Request::Quit, WindowVisibility::Hidden, true);
            dialog.action(Action::PowerOff);
            dialog.rejected();
            assert_eq!(dialog.phase, Phase::Choosing { power_off: true });
            dialog.action(Action::Cancel);
            assert_eq!(dialog.state().response, Response::Hide);
        }
    }
}
