use openut_runtime::setup::Failure;

pub(in crate::run) fn probe_source<T>(
    hub_running: bool,
    open_dongle: impl FnOnce() -> Option<T>,
) -> Result<T, Failure> {
    if hub_running {
        return Err(Failure::HubRunning);
    }
    open_dongle().ok_or(Failure::DongleRemoved)
}

pub(in crate::run) fn waiting_for_tracker(
    now_ms: u64,
    deadline_ms: u64,
    block: Option<Failure>,
) -> bool {
    now_ms < deadline_ms && block == Some(Failure::NoTrackers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_start_probe_uses_current_hub_and_dongle_state() {
        assert_eq!(
            probe_source::<()>(true, || panic!("Hub has priority")),
            Err(Failure::HubRunning)
        );
        assert_eq!(
            probe_source::<()>(false, || None),
            Err(Failure::DongleRemoved)
        );
        assert_eq!(
            probe_source(false, || Some("new read handle")),
            Ok("new read handle")
        );
    }

    #[test]
    fn recovery_waits_only_for_fresh_tracker_reports_with_a_deadline() {
        assert!(waiting_for_tracker(1, 2_000, Some(Failure::NoTrackers)));
        assert!(!waiting_for_tracker(1, 2_000, None));
        for failure in [
            Failure::HubRunning,
            Failure::DongleRemoved,
            Failure::SendingDisabled,
        ] {
            assert!(!waiting_for_tracker(1, 2_000, Some(failure)));
        }
        assert!(!waiting_for_tracker(
            2_000,
            2_000,
            Some(Failure::NoTrackers)
        ));
    }
}
