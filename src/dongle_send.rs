//! Queues and checks typed K4 reports before handing them to a sender.

use openut_command::Report;

pub mod gate;
pub mod queue;
pub mod worker;

pub use gate::{Applied, GateBroken, GateVersion, Handed, SendGate, SendSeq, Started};
pub use queue::SendQueue;
pub use worker::{SendWorker, SubmitError, WorkerClosed, WorkerResult, WorkerStartError};

/// Called only after the send gate has checked the report's metadata.
pub trait FeatureSink {
    fn send(&mut self, report: &Report) -> bool;
}

#[cfg(all(windows, feature = "unverified-commands"))]
mod windows {
    use std::ffi::CString;
    use std::sync::Arc;

    use hidapi::{HidApi, HidDevice};

    use super::{FeatureSink, Report, SendGate, SendWorker, WorkerStartError};

    struct WindowsSink(HidDevice);

    impl FeatureSink for WindowsSink {
        fn send(&mut self, report: &Report) -> bool {
            self.0.send_feature_report(&with_report_id(report)).is_ok()
        }
    }

    fn with_report_id(report: &Report) -> [u8; 65] {
        // hidapi takes the report ID in byte 0, followed by the 64-byte payload.
        let mut bytes = [0; 65];
        bytes[1..].copy_from_slice(report.as_bytes_for_transport());
        bytes
    }

    /// Open a second handle to the reader's exact device path on the worker thread.
    pub fn spawn_windows_worker(
        gate: Arc<SendGate>,
        device_path: CString,
    ) -> Result<SendWorker, WorkerStartError> {
        SendWorker::spawn(gate, move || {
            let api = HidApi::new().ok()?;
            api.open_path(&device_path).ok().map(WindowsSink)
        })
    }

    #[cfg(test)]
    mod tests {
        use std::sync::Arc;

        use openut_command::{CommandId, FwStage, TrackerAddress, TrackerCommand, tracker_builder};
        use openut_runtime::Current;

        use super::{HidApi, SendGate, spawn_windows_worker, with_report_id};

        #[test]
        fn report_id_precedes_typed_payload() {
            let report = tracker_builder(CommandId::Tc09)
                .expect("trial command")
                .build(
                    TrackerAddress::from_bytes([0, 0, 0, 0, 1]),
                    TrackerCommand::FwStage(FwStage::BeforeTracking),
                )
                .expect("assemble synthetic report")
                .remove(0);

            let bytes = with_report_id(&report);
            assert_eq!(bytes[0], 0);
            assert_eq!(&bytes[1..], report.as_bytes_for_transport());
        }

        #[test]
        #[ignore = "requires a uniquely connected Windows VIVE Ultimate Tracker dongle"]
        fn opens_two_handles_without_sending() {
            let Ok(api) = HidApi::new() else {
                panic!("HID device enumeration failed");
            };
            // Match the read adapter's device selection without exposing its path.
            let mut candidates = api.device_list().filter(|device| {
                device.vendor_id() == 0x0bb4
                    && device.product_id() == 0x0350
                    && matches!(device.interface_number(), -1 | 0)
            });
            let dongle = candidates.next().expect("target dongle missing");
            assert!(candidates.next().is_none(), "target dongle is ambiguous");
            let Ok(receive_handle) = api.open_path(dongle.path()) else {
                panic!("first HID handle could not be opened");
            };
            let current = Current::default();
            let gate = Arc::new(SendGate::new(current));
            gate.publish(current, true).expect("stop sending");
            let worker = spawn_windows_worker(gate, dongle.path().to_owned())
                .expect("second HID handle could not be opened");

            drop(worker);
            drop(receive_handle);
        }
    }
}

#[cfg(all(windows, feature = "unverified-commands"))]
pub use windows::spawn_windows_worker;
