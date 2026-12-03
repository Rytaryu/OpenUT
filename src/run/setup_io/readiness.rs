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
}
