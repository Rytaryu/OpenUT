//! Observes VIVE Hub independently of the dongle reader.

use std::time::{Duration, Instant};

const CHECK_INTERVAL: Duration = Duration::from_secs(2);

pub(super) struct HubStatus {
    running: bool,
    checked_at: Instant,
}

impl HubStatus {
    pub(super) fn new(running: bool, checked_at: Instant) -> Self {
        Self {
            running,
            checked_at,
        }
    }

    #[cfg(windows)]
    pub(super) fn running(&self) -> bool {
        self.running
    }

    pub(super) fn message(&self) -> &'static str {
        if self.running {
            "VIVE Hub のトラッカー用サーバーが動いています。OpenUT はドングルの読み取りだけを行います。"
        } else {
            "VIVE Hub のトラッカー用サーバーは動いていません。OpenUT はドングルの読み取りだけを行います。"
        }
    }

    pub(super) fn poll(
        &mut self,
        now: Instant,
        probe: impl FnOnce() -> bool,
    ) -> Option<&'static str> {
        if now.duration_since(self.checked_at) < CHECK_INTERVAL {
            return None;
        }
        self.checked_at = now;
        let running = probe();
        if running == self.running {
            return None;
        }
        self.running = running;
        Some(self.message())
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::num::NonZeroU32;
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc::{self, Receiver};

    use openut_bridge::Payload;
    use openut_dongle::decode::{Decoder, DongleEvent};
    use openut_dongle::record::{Record, RecordReader};
    use openut_dongle::run::{ReadOutcome, ReportSource, SystemClock};
    use openut_space::{AxisMap, BodyRotation};

    use super::super::capture::{CaptureItem, capture};
    use super::super::pipeline::Pipeline;
    use super::*;

    struct SimulatedDongle(Receiver<Vec<u8>>);

    impl ReportSource for SimulatedDongle {
        fn read_timeout(&mut self, timeout: Duration) -> ReadOutcome {
            self.0
                .recv_timeout(timeout)
                .map_or(ReadOutcome::Idle, ReadOutcome::Report)
        }
    }

    #[test]
    fn tracks_sampled_changes_and_reports_each_once() {
        let start = Instant::now();
        let mut hub = HubStatus::new(false, start);
        assert!(hub.message().contains("動いていません"));
        #[cfg(windows)]
        assert!(!hub.running());

        let before_check = start + CHECK_INTERVAL - Duration::from_millis(1);
        assert_eq!(hub.poll(before_check, || panic!("polled too early")), None);
        assert!(
            hub.poll(start + CHECK_INTERVAL, || true)
                .unwrap()
                .contains("動いています")
        );
        #[cfg(windows)]
        assert!(hub.running());
        assert_eq!(hub.poll(start + CHECK_INTERVAL * 2, || true), None);
        #[cfg(windows)]
        assert!(hub.running());
        assert!(
            hub.poll(start + CHECK_INTERVAL * 3, || false)
                .unwrap()
                .contains("動いていません")
        );
        assert_eq!(hub.poll(start + CHECK_INTERVAL * 4, || false), None);
        #[cfg(windows)]
        assert!(!hub.running());
    }

    #[test]
    fn keeps_producing_poses_when_hub_is_running_stops_and_starts_again() {
        let mut recording = RecordReader::new(Cursor::new(include_str!(
            "../../tests/fixtures/dongle/m2-3-three-trackers.jsonl"
        )))
        .unwrap();
        let mut decoder = Decoder::default();
        let (send_report, receive_report) = mpsc::channel();
        let mut pipeline = Pipeline::new(
            NonZeroU32::MIN,
            0,
            AxisMap::IDENTITY,
            BodyRotation::IDENTITY,
        );
        let start = Instant::now();
        let mut hub = HubStatus::new(true, start);
        assert!(hub.message().contains("動いています"));

        capture(
            SimulatedDongle(receive_report),
            SystemClock::new(),
            &AtomicBool::new(false),
            |_| {},
            |stream, _| {
                let steps = [
                    (true, None, 0),
                    (false, Some("動いていません"), 1),
                    (true, Some("動いています"), 2),
                ];
                for (step, (running, expected_notice, expected_device)) in (1..).zip(steps) {
                    let notice = hub.poll(start + CHECK_INTERVAL * step, || running);
                    match expected_notice {
                        Some(expected) => assert!(notice.unwrap().contains(expected)),
                        None => assert!(notice.is_none()),
                    }
                    // Simulate already-connected trackers; pairing/identification is
                    // tested separately from changes in the Hub process status.
                    let report = loop {
                        let Some(record) = recording.read_record().unwrap() else {
                            panic!("expected a synthetic HID pose report");
                        };
                        if let Record::Input(report) = record
                            && matches!(decoder.decode(&report.bytes), DongleEvent::Pose { .. })
                        {
                            break report;
                        }
                    };
                    send_report.send(report.bytes).unwrap();
                    let report = loop {
                        let item = stream.recv_timeout(Duration::from_secs(2)).unwrap();
                        if let CaptureItem::Report(report) = item {
                            break report;
                        }
                    };
                    let actual_device = pipeline
                        .report(&report, report.mono_us)
                        .into_iter()
                        .find_map(|packet| match packet.payload {
                            Payload::Pose(pose) => Some(pose.device),
                            Payload::DeviceList(_) => None,
                        });
                    assert_eq!(actual_device, Some(expected_device));
                }
                Ok(())
            },
        )
        .unwrap();
    }
}
