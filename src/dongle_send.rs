//! Queues and checks typed K4 reports before handing them to a sender.

use openut_command::Report;
use openut_dongle::decode::SlotStatus;
use openut_runtime::Slot;
use openut_runtime::wake::ReceivedSlots;

pub mod gate;
pub mod queue;
pub mod worker;

pub use gate::{Applied, GateBroken, GateVersion, Handed, SendGate, SendSeq, Started};
pub use queue::SendQueue;
pub use worker::{SendWorker, SubmitError, WorkerClosed, WorkerResult, WorkerStartError};

/// Called only after the send gate has checked the report's metadata.
pub trait FeatureSink {
    fn send(&mut self, report: &Report) -> bool;

    /// Read a response to a successful slot-status query on this handle.
    fn pairing_slots(&mut self) -> Option<[SlotStatus; Slot::COUNT]> {
        None
    }

    /// Read the status and mark when it arrived, on the reader's monotonic clock.
    fn timed_pairing_slots(&mut self, now_us: &dyn Fn() -> u64) -> Option<ReceivedSlots> {
        let slots = self.pairing_slots()?;
        Some(ReceivedSlots {
            received_at_us: now_us(),
            slots,
        })
    }
}

#[cfg(all(windows, feature = "unverified-commands"))]
mod windows {
    use std::ffi::CString;
    use std::sync::Arc;

    use hidapi::{HidApi, HidDevice};
    use openut_dongle::decode::{Decoder, DongleEvent};

    use super::{FeatureSink, ReceivedSlots, Report, SendGate, SendWorker, WorkerStartError};

    struct WindowsSink(HidDevice);

    impl FeatureSink for WindowsSink {
        fn send(&mut self, report: &Report) -> bool {
            self.0.send_feature_report(&with_report_id(report)).is_ok()
        }

        fn timed_pairing_slots(&mut self, now_us: &dyn Fn() -> u64) -> Option<ReceivedSlots> {
            read_pairing_slots(|buffer| {
                let len = self.0.get_feature_report(buffer).ok()?;
                Some((len, now_us()))
            })
        }
    }

    fn read_pairing_slots(
        mut read: impl FnMut(&mut [u8; 65]) -> Option<(usize, u64)>,
    ) -> Option<ReceivedSlots> {
        let mut decoder = Decoder::default();
        // The report ID is 0. An unrelated or short reply cannot complete DC-04.
        for _ in 0..10 {
            let mut buffer = [0; 65];
            let (received, received_at_us) = read(&mut buffer)?;
            if let DongleEvent::RfStatus { slots } = decoder.decode(buffer.get(..received)?) {
                return Some(ReceivedSlots {
                    received_at_us,
                    slots,
                });
            }
        }
        None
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
        now_us: impl Fn() -> u64 + Send + 'static,
    ) -> Result<SendWorker, WorkerStartError> {
        SendWorker::spawn_with_clock(gate, now_us, move || {
            let api = HidApi::new().ok()?;
            api.open_path(&device_path).ok().map(WindowsSink)
        })
    }

    #[cfg(test)]
    mod tests {
        use std::sync::Arc;

        use openut_command::{CommandId, FwStage, TrackerAddress, TrackerCommand, tracker_builder};
        use openut_runtime::Current;

        use super::{HidApi, SendGate, read_pairing_slots, spawn_windows_worker, with_report_id};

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
        fn feature_reply_requires_a_complete_status_with_the_matching_opcode() {
            let mut status = vec![0; 30];
            status[1..3].copy_from_slice(&[0x1e, 29]);
            for slot in status[10..].as_chunks_mut::<4>().0 {
                slot[0] = 3;
            }
            status[18..22].copy_from_slice(&[5, 12, 0, 2]);
            let lost = vec![0, 0x1d, 2];
            let short = vec![0, 0x1e, 29];
            let mut replies = [lost, short, status].into_iter();
            let mut received_at_us = 0;
            let reply = read_pairing_slots(|buffer| {
                assert_eq!(buffer[0], 0);
                let reply = replies.next().unwrap();
                buffer[..reply.len()].copy_from_slice(&reply);
                received_at_us += 100;
                Some((reply.len(), received_at_us))
            })
            .unwrap();
            assert_eq!(reply.received_at_us, 300);
            let slots = reply.slots;
            assert_eq!(slots[0].status, 3);
            assert_eq!(slots[2].status, 5);
            assert_eq!(slots[2].timeout_ms, 12);
            assert_eq!(slots[2].flags, 2);

            let mut reads = 0;
            assert!(
                read_pairing_slots(|_| {
                    reads += 1;
                    Some((0, 0))
                })
                .is_none()
            );
            assert_eq!(reads, 10);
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
            let worker = spawn_windows_worker(gate, dongle.path().to_owned(), || 0)
                .expect("second HID handle could not be opened");

            drop(worker);
            drop(receive_handle);
        }
    }
}

#[cfg(all(windows, feature = "unverified-commands"))]
pub use windows::spawn_windows_worker;
