#[derive(Default)]
pub(super) struct ProbeState {
    pub(super) openings: u32,
    visible: bool,
    quitting: bool,
}

impl ProbeState {
    pub(super) fn show(&mut self) -> bool {
        if self.quitting {
            return false;
        }
        if !self.visible {
            self.visible = true;
            self.openings = self.openings.saturating_add(1);
        }
        true
    }

    pub(super) fn hide_on_close(&mut self) -> bool {
        if self.quitting {
            return false;
        }
        self.visible = false;
        true
    }

    pub(super) fn quit(&mut self) {
        self.quitting = true;
    }
}

#[cfg(test)]
mod tests {
    use super::ProbeState;

    #[test]
    fn hides_and_reopens_the_same_session_until_explicit_quit() {
        let mut state = ProbeState::default();
        assert_eq!(state.openings, 0);
        assert!(state.show());
        assert_eq!(state.openings, 1);
        assert!(state.show());
        assert_eq!(state.openings, 1);
        assert!(state.hide_on_close());
        assert!(state.show());
        assert_eq!(state.openings, 2);
        assert!(state.hide_on_close());
        state.quit();
        assert!(!state.hide_on_close());
        assert!(!state.show());
        assert_eq!(state.openings, 2);
    }
}
