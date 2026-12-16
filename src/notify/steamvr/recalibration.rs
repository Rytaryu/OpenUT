//! One recalibration notice per false-to-true episode, without clock or I/O.

#[derive(Default)]
pub(crate) struct RecalibrationNotice {
    previous: bool,
    pending_epoch: Option<u64>,
}

impl RecalibrationNotice {
    pub(crate) fn observe(
        &mut self,
        needs_recalibration: bool,
        calibrating: bool,
        connected_epoch: Option<u64>,
        dashboard_visible: bool,
        hmd_worn: Option<bool>,
    ) -> bool {
        let rising = needs_recalibration && !self.previous;
        self.previous = needs_recalibration;
        let cancelled = !needs_recalibration || calibrating || dashboard_visible;
        if cancelled || self.pending_epoch != connected_epoch {
            self.pending_epoch = None;
        }
        if rising && !cancelled {
            self.pending_epoch = connected_epoch;
        }
        if self.pending_epoch.is_some() && hmd_worn != Some(false) {
            self.pending_epoch = None;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rising_at_startup_or_later_emits_once_for_worn_or_unknown_hmd() {
        for worn in [Some(true), None] {
            let mut gate = RecalibrationNotice::default();
            assert!(gate.observe(true, false, Some(4), false, worn));
            for _ in 0..100 {
                assert!(!gate.observe(true, false, Some(4), false, worn));
            }
            assert!(!gate.observe(false, false, Some(4), false, worn));
            assert!(gate.observe(true, false, Some(4), false, worn));
        }
    }

    #[test]
    fn not_worn_waits_for_same_connection_and_unknown_is_immediate() {
        let mut gate = RecalibrationNotice::default();
        assert!(!gate.observe(true, false, Some(1), false, Some(false)));
        assert!(!gate.observe(true, false, Some(1), false, Some(false)));
        assert!(gate.observe(true, false, Some(1), false, Some(true)));
        assert!(!gate.observe(true, false, Some(1), false, Some(true)));
        let mut gate = RecalibrationNotice::default();
        assert!(!gate.observe(true, false, Some(1), false, Some(false)));
        assert!(gate.observe(true, false, Some(1), false, None));
    }

    #[test]
    fn pending_episode_is_cancelled_by_start_clear_dashboard_quit_or_epoch_change() {
        for (needs, calibrating, epoch, visible) in [
            (true, true, Some(1), false),
            (false, false, Some(1), false),
            (true, false, Some(1), true),
            (true, false, None, false),
            (true, false, Some(2), false),
        ] {
            let mut gate = RecalibrationNotice::default();
            assert!(!gate.observe(true, false, Some(1), false, Some(false)));
            assert!(!gate.observe(needs, calibrating, epoch, visible, Some(true)));
            if needs {
                assert!(!gate.observe(true, false, Some(2), false, Some(true)));
            }
        }
    }

    #[test]
    fn handled_keep_follow_changes_without_a_rising_flag_do_not_emit() {
        let mut gate = RecalibrationNotice::default();
        for _ in 0..10 {
            assert!(!gate.observe(false, false, Some(3), false, Some(true)));
        }
    }
}
