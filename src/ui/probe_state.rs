#[derive(Debug, PartialEq, Eq)]
pub(super) enum OpenWindow {
    Create,
    Show,
}

#[derive(Default)]
pub(super) struct ProbeState {
    pub(super) openings: u32,
    visible: bool,
}

impl ProbeState {
    pub(super) fn open(&mut self) -> OpenWindow {
        let action = if self.openings == 0 {
            OpenWindow::Create
        } else {
            OpenWindow::Show
        };
        if !self.visible {
            self.visible = true;
            self.openings = self.openings.saturating_add(1);
        }
        action
    }

    pub(super) fn visible(&self) -> bool {
        self.visible
    }

    pub(super) fn hide(&mut self) {
        self.visible = false;
    }
}

#[cfg(test)]
mod tests {
    use super::{OpenWindow, ProbeState};

    #[test]
    fn first_open_creates_the_window_and_later_opens_reuse_it() {
        let mut state = ProbeState::default();
        assert_eq!(state.openings, 0);
        assert!(!state.visible());
        assert_eq!(state.open(), OpenWindow::Create);
        assert_eq!(state.openings, 1);
        assert_eq!(state.open(), OpenWindow::Show);
        assert_eq!(state.openings, 1);
        state.hide();
        assert_eq!(state.open(), OpenWindow::Show);
        assert_eq!(state.openings, 2);
    }
}
